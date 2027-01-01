//! Preview is the human's opportunity to inspect the collected brief,
//! chosen check commands, context, provider split and estimated call count.
use super::*;

fn entries(v: &V) -> Result<Vec<V>> {
    let items = match v {
        V::Null => Vec::new(),
        V::Array(items) => items.clone(),
        V::String(s) => s
            .lines()
            .filter(|s| !s.trim().is_empty())
            .map(|s| json!(s))
            .collect(),
        _ => bail!("Use text or a list of brief entries"),
    };
    ensure!(items.len() <= 64, "Too many brief items");
    Ok(items)
}
pub(in crate::workflows) fn section(description: &str, name: &str) -> Vec<V> {
    let mut rows = vec![];
    let mut active = false;
    for line in description
        .lines()
        .map(|s| s.trim().trim_start_matches('#').trim())
    {
        let (key, value) = line.split_once(':').unwrap_or((line, ""));
        if [
            "Acceptance criteria",
            "Acceptance",
            "Constraints",
            "Out of scope",
            "Verify",
            "Base branch",
        ]
        .iter()
        .any(|h| key.eq_ignore_ascii_case(h))
        {
            active = key.eq_ignore_ascii_case(name)
                || (name == "Acceptance criteria" && key.eq_ignore_ascii_case("Acceptance"));
            if active && !value.trim().is_empty() {
                rows.push(json!(value.trim()))
            }
        } else if active && name != "Verify" && !line.is_empty() {
            let row = line.trim_start_matches(['-', '*', ' ']);
            rows.push(json!(
                row.strip_prefix("[ ] ")
                    .or_else(|| row.strip_prefix("[x] "))
                    .unwrap_or(row)
            ));
        }
    }
    rows
}
fn criteria(raw: Vec<V>) -> Result<Vec<V>> {
    raw.iter()
        .enumerate()
        .map(|(i, v)| {
            let mut item = v
                .as_str()
                .or_else(|| v["text"].as_str())
                .context("Acceptance needs an observable behavior")?
                .trim();
            let mut evidence = v["evidence"].as_str().unwrap_or("test");
            if let Some((tag, rest)) = item.strip_prefix('[').and_then(|s| s.split_once(']'))
                && (matches!(tag, "test" | "docs" | "diff" | "live") || tag.starts_with("ci:"))
            {
                evidence = tag;
                item = rest.trim();
            }
            ensure!(
                !item.is_empty()
                    && (matches!(evidence, "test" | "docs" | "diff" | "live")
                        || evidence.starts_with("ci:") && evidence.len() > 3),
                "Use test, docs, diff, live or ci:<job> as evidence"
            );
            Ok(json!({"id":format!("A{}",i+1),"text":item,"evidence":evidence}))
        })
        .collect()
}

fn context(repo: &Path, v: &V) -> Result<Vec<V>> {
    let mut total = 0;
    entries(v)?
        .iter()
        .map(|field| {
            let name = field.as_str().context("Expected a context path")?;
            let file = repo
                .join(name)
                .canonicalize()
                .with_context(|| format!("Missing context file {name}"))?;
            ensure!(
                file.starts_with(repo) && file.is_file(),
                "Context must be a file in the selected repository"
            );
            let mut content = String::new();
            fs::File::open(&file)?
                .take(65537)
                .read_to_string(&mut content)?;
            total += content.len();
            ensure!(
                content.len() <= 65536 && total <= 131072 && !content.contains('\0'),
                "Use up to 128 KiB of text context and 64 KiB per file"
            );
            Ok(json!({"path":file.strip_prefix(repo)?,"content":content}))
        })
        .collect()
}

pub(super) fn preview(root: &Path, q: &V) -> Result<V> {
    let repo = git::repository(Path::new(text(q, "repo")?))?;
    let story = q["story"].as_str().filter(|s| !s.is_empty());
    if let Some(key) = story {
        ensure!(
            regex::Regex::new("^[A-Z][A-Z0-9_]{0,48}-[1-9][0-9]{0,15}$")?.is_match(key),
            "Expected a Jira issue key"
        );
    }
    let source = if let Some(key) = story
        && !q["parent"].is_string()
    {
        epic::story(root, key)?
    } else {
        V::Null
    };
    // Epic pins the story text during wave approval. Keep that evidence
    // separate from the goal and never fetch a newer version for a child.
    let description = if q["parent"].is_string() && q["jira"] == false {
        q["story_evidence"].as_str()
    } else {
        source["description"].as_str()
    }
    .unwrap_or_default();
    let goal = q["goal"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| source["summary"].as_str())
        .context("Enter a feature goal or select a story")?;
    ensure!(goal.len() <= 16 * 1024, "Feature goal is too long");
    let mut acceptance = entries(&q["acceptance"])?;
    if acceptance.is_empty() {
        acceptance = section(description, "Acceptance criteria")
    }
    let mut questions = vec![];
    if acceptance.is_empty() {
        acceptance.push(json!(goal));
        questions.push("What outcome proves the feature works?")
    }
    let mut constraints = entries(&q["constraints"])?
        .iter()
        .map(|v| {
            let item = v
                .as_str()
                .or_else(|| v["text"].as_str())
                .context("Expected constraint text")?;
            let source = v["source"].as_str().unwrap_or("user");
            ensure!(
                matches!(source, "user" | "story" | "inferred" | "reviewer"),
                "Invalid constraint source"
            );
            Ok(json!({"source":source,"text":item}))
        })
        .collect::<Result<Vec<_>>>()?;
    for item in section(description, "Constraints") {
        let constraint = json!({"source":"story","text":item});
        if !constraints.contains(&constraint) {
            constraints.push(constraint);
        }
    }
    let mut exclusions = entries(&q["exclusions"])?;
    for item in section(description, "Out of scope") {
        if !exclusions.contains(&item) {
            exclusions.push(item);
        }
    }
    if exclusions.is_empty() && constraints.is_empty() {
        questions.push("Which boundaries must remain unchanged?")
    }
    let context = context(&repo, &q["context"])?;
    if context.is_empty() {
        questions.push("Are there reference files or examples to include?")
    }
    let provided = description
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Base branch:"))
        .map(str::trim)
        .find(|s| !s.is_empty());
    let base = q["base"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or(provided)
        .unwrap_or("HEAD");
    let pin = git::pin(&repo, base)?;
    let dirty = !git::read(
        &repo,
        &["status", "--porcelain", "--untracked-files=normal"],
    )?
    .is_empty();
    let execution = flock::profile(root, q)?;
    if q["execution"].is_object() {
        let mut approved = q["execution"].clone();
        approved["calls"] = approved["feature_calls"].clone();
        ensure!(
            approved == execution,
            "Feature routes changed since the parent was approved"
        );
    }
    if q["codex"] == true {
        ensure!(
            execution["roles"]["auditor"]["provider"] == "codex",
            "Choose a profile with a Codex final reviewer"
        );
    }
    let mut request = q.clone();
    request["repo"] = json!(repo);
    let mut gate = gate::config(&request)?;
    if q["parent"].is_null() {
        gate::suggest_formatter(&repo, text(&pin, "sha")?, &mut gate)?;
    }
    let suggestion = section(description, "Verify");
    let id = format!("feature-{}", uuid::Uuid::new_v4());
    let dir = root.canonicalize()?.join("flock").join(&id);
    let slug = format!(
        "flock-{}{}",
        story
            .map(|s| format!("{}-", s.to_lowercase()))
            .unwrap_or_default(),
        &id[8..20]
    );
    for key in ["max_retries", "max_fix_rounds"] {
        ensure!(
            q[key].is_null() || q[key].is_u64(),
            "Expected a nonnegative {key}"
        );
    }
    let retries = q["max_retries"].as_u64().unwrap_or(1);
    let rounds = q["max_fix_rounds"].as_u64().unwrap_or(2);
    ensure!(
        retries <= 5 && rounds <= 2,
        "Use 0-5 retries and 0-2 repair rounds"
    );
    let brief = json!({"goal":goal,"story":story,"description":description,"acceptance":criteria(acceptance)?,
        "constraints":constraints,"exclusions":exclusions,"context":context,"suggestedChecks":suggestion});
    let mut plan = json!({"id":id,"repo":repo,"goal":goal,"story":story,"owner":q["owner"],"parent":q["parent"],"stackedOn":q["stackedOn"],"epic":q["epic"],
        "base":base,"baseSha":pin["sha"],"pin":pin,"dirty":dirty,"runDir":dir,"worktree":dir.join("worktree"),
        "branch":format!("agt/feature-{slug}"),"reviewSlug":slug,"brief":brief,"gate":gate,"execution":execution,
        "profile":execution["name"],"gated":q["gated"]==true,"grill":q["grill"]==true,"questions":questions,
        "maxRetries":retries,"maxFixRounds":rounds,"jira":source.is_object() && q["jira"]==true,"jiraOrigin":source["origin"]});
    writable::feature(root, q, &mut plan)?;
    let build = writable::includes(&plan, "build");
    let interview = plan["grill"] == true;
    let mut planned = json!({});
    for role in flock::FEATURE_ROLES
        .into_iter()
        .filter(|role| build || *role == "planner")
        .chain(interview.then_some("researcher"))
    {
        let provider = text(&execution["roles"][role], "provider")?;
        increment(&mut planned[provider]);
        if let Some(limit) = execution["provider_calls"][provider].as_u64() {
            ensure!(
                planned[provider].as_u64().unwrap() <= limit,
                "The {provider} call cap cannot cover the minimum Feature stages"
            );
        }
    }
    plan["minimumByProvider"] = planned;
    plan["limits"] = json!({"minimumCalls":(if build {6} else {1})+u64::from(interview),"calls":execution["calls"],
        "parallel":execution["parallel"],"providerCalls":execution["provider_calls"],"seconds":execution["seconds"]});
    ensure!(
        plan["limits"]["calls"].as_u64() >= plan["limits"]["minimumCalls"].as_u64(),
        "Choose a profile with enough Feature calls for planning, building, review and reporting"
    );
    Ok(plan)
}

pub(super) fn write(run: &Run) -> Result<()> {
    let mut md = format!(
        "# Feature brief\n\n{}\n\n## Acceptance\n",
        text(run, "goal")?
    );
    for item in array(&run["brief"]["acceptance"]) {
        md.push_str(&format!(
            "- {} [{}] {}\n",
            text(item, "id")?,
            text(item, "evidence")?,
            text(item, "text")?
        ));
    }
    md.push_str("\n## Scope and context\n\n");
    md.push_str(&serde_json::to_string_pretty(&run["brief"])?);
    save_file(&run.dir().join("brief.md"), &md)
}

pub(super) fn interview(run: &mut Run) -> Result<()> {
    let prompt = "Review the supplied brief and repository. Ask up to four concise questions about unresolved behavior, risks, evidence and assumptions. Only ask what is missing. Return JSON {\"questions\":[\"...\"]}.";
    let cwd = Path::new(text(run, "repo")?).to_path_buf();
    let result = build::ask(run, "researcher", prompt, cwd, false)?;
    let questions = result["questions"]
        .as_array()
        .context("Missing interview questions")?;
    ensure!(
        questions.iter().all(V::is_string),
        "Invalid interview question"
    );
    if questions.is_empty() {
        return run.stage("setup");
    }
    run["question"] = json!(questions.iter().take(4).collect::<Vec<_>>());
    run["state"] = json!("waiting");
    run.save()
}
pub(super) fn decide(run: &mut Run, q: &V) -> Result<()> {
    let decision = text(q, "decision")?;
    ensure!(
        matches!(decision, "approve" | "revise"),
        "Choose approve, revise or cancel"
    );
    if let Some(input) = q["text"].as_str().filter(|s| !s.trim().is_empty()) {
        ensure!(input.len() <= 16384, "Revision is too long");
        push(
            &mut run["brief"]["constraints"],
            json!({"source":"user","text":input}),
        );
    } else {
        ensure!(decision != "revise", "Enter the changes to make")
    }
    run["question"] = V::Null;
    match text(run, "stage")? {
        "interview" => {
            run["stage"] = json!(if decision == "revise" {
                "interview"
            } else {
                "setup"
            })
        }
        "plan" => {
            write(run)?;
            if decision == "revise" {
                run["priorPlan"] = run["plan"].take();
            } else {
                run["stage"] = json!("build")
            }
        }
        _ => bail!("This stage cannot be approved"),
    }
    Ok(())
}
