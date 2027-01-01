//! Compile a JS strategy once in the isolated workflow VM. There is no worker
//! exchange during preview. Each operation has a unique stable name and the
//! resulting plan lives in the same receipt and journal as its effects.
use super::*;
use std::io::Write;
use std::process::{Command, Stdio};

fn evaluate(root: &Path, source: &V, input: &V) -> Result<V> {
    let request = json!({"source":source,"input":input,"strategy":true}).to_string();
    ensure!(
        request.len() < script::LIMIT as usize,
        "Strategy input too large"
    );
    let dir = tempfile::tempdir_in(root)?;
    let mut child = Command::new(host::current_exe()?)
        .arg("workflow-vm")
        .current_dir(dir.path())
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = writeln!(child.stdin.take().unwrap(), "{request}");
    let output = child.wait_with_output()?;
    ensure!(
        output.status.success(),
        "Cannot evaluate strategy on this host"
    );
    sent?;
    let mut reply: V = serde_json::from_slice(&output.stdout)
        .context("Return a strategy without calling workers or host operations")?;
    if let Some(message) = reply["error"].as_str() {
        bail!("Strategy: {message}");
    }
    ensure!(
        reply["done"].is_object() && output.stdout.len() <= 65536,
        "Return a strategy up to 64 KiB"
    );
    Ok(reply["done"].take())
}

fn fields(value: &V, names: &[&str]) -> Result<()> {
    let obj = value.as_object().context("Expected strategy object")?;
    ensure!(
        obj.len() == names.len() && names.iter().all(|k| obj.contains_key(*k)),
        "Expected exactly these strategy fields: {}",
        names.join(", ")
    );
    if let Some(prompt) = obj.get("prompt") {
        ensure!(
            prompt
                .as_str()
                .is_some_and(|p| p.len() <= 4096 && !p.trim().is_empty() && !p.contains('\0')),
            "Use a nonempty prompt up to 4096 bytes"
        );
    }
    Ok(())
}

fn steps(plan: &V) -> Result<Vec<&str>> {
    plan["steps"]
        .as_array()
        .context("Expected strategy steps")?
        .iter()
        .map(|s| s["op"].as_str().context("Missing strategy operation"))
        .collect()
}

fn find<'a>(plan: &'a V, op: &str) -> &'a V {
    plan["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["op"] == op)
        .unwrap_or(&V::Null)
}

pub(super) fn step<'a>(run: &'a V, op: &str) -> &'a V {
    find(&run["strategy"], op)
}

// Runs created before strategies retain their original controller semantics.
pub(super) fn includes(run: &V, op: &str) -> bool {
    run["strategy"].is_null() || step(run, op).is_object()
}

fn change(plan: &V, input: &V, child: bool) -> Result<()> {
    fields(plan, &["steps"])?;
    let ops = steps(plan)?;
    let interview = ops.first() == Some(&"interview");
    ensure!(!child || !interview, "A child cannot open an interview");
    ensure!(
        input["grill"] != true || interview,
        "Keep the requested interview"
    );
    if interview {
        fields(find(plan, "interview"), &["op", "prompt"])?;
    }
    let tail = &ops[usize::from(interview)..];
    ensure!(
        matches!(
            tail,
            ["plan"]
                | ["plan", "build", "assess", "audit", "report"]
                | ["plan", "build", "assess", "audit", "report", "propose"]
        ),
        "Plan first. A checked change requires build, assess, audit and report before an optional proposal"
    );
    let planning = find(plan, "plan");
    fields(planning, &["op", "approval", "prompt"])?;
    ensure!(
        planning["approval"].is_boolean()
            && (input["gated"] != true || planning["approval"] == true)
            && (!child || planning["approval"] == false),
        "Keep requested approval gates and use parent approval for children"
    );
    ensure!(
        !child || tail.last() == Some(&"propose"),
        "A delegated child must return a local review"
    );
    if tail.len() == 1 {
        return Ok(());
    }
    let build = find(plan, "build");
    let assess = find(plan, "assess");
    fields(build, &["op", "prompt", "retries"])?;
    fields(assess, &["op", "prompt", "order", "repairs"])?;
    ensure!(
        build["retries"].is_u64()
            && build["retries"].as_u64() <= input["maxRetries"].as_u64()
            && assess["repairs"].is_u64()
            && assess["repairs"].as_u64() <= input["maxFixRounds"].as_u64(),
        "Strategy exceeds approved retries or repairs"
    );
    ensure!(
        matches!(
            assess["order"].as_str(),
            Some("parallel" | "acceptance-first" | "critique-first")
        ),
        "Invalid assessment order"
    );
    for op in ["audit", "report"] {
        fields(find(plan, op), &["op", "prompt"])?;
    }
    if tail.last() == Some(&"propose") {
        let proposal = find(plan, "propose");
        fields(proposal, &["op", "when"])?;
        ensure!(
            proposal["when"] == "always" || !child && proposal["when"] == "clean",
            "Choose always or clean, and always for delegated reviews"
        );
    }
    Ok(())
}

fn delivery(plan: &V, input: &V) -> Result<()> {
    let ops = steps(plan)?;
    ensure!(
        matches!(
            ops.as_slice(),
            ["prioritize", "research"]
                | ["prioritize", "research", "delegate"]
                | ["prioritize", "research", "delegate", "delivery"]
        ),
        "Prioritize and research before optional delegation and delivery"
    );
    let priority = find(plan, "prioritize");
    fields(priority, &["op", "order"])?;
    let mut order = priority["order"]
        .as_array()
        .context("Expected story order")?
        .iter()
        .map(|v| v.as_str().context("Expected story key"))
        .collect::<Result<Vec<_>>>()?;
    let mut expected = input["stories"]
        .as_array()
        .context("Missing stories")?
        .iter()
        .map(|v| v["key"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    order.sort_unstable();
    expected.sort_unstable();
    ensure!(order == expected, "Order every story exactly once");
    let research = find(plan, "research");
    fields(research, &["op", "prompt", "width", "batches"])?;
    ensure!(
        matches!(research["batches"].as_u64(), Some(1 | 2))
            && research["width"]
                .as_u64()
                .is_some_and(|v| v > 0 && Some(v) <= input["concurrency"].as_u64()),
        "Choose one or two research batches within approved concurrency"
    );
    if ops.len() == 2 {
        return fields(plan, &["steps"]);
    }
    fields(plan, &["steps", "child"])?;
    let delegate = find(plan, "delegate");
    fields(delegate, &["op", "approval"])?;
    ensure!(
        delegate["approval"].is_boolean()
            && (input["unattended"] == true || delegate["approval"] == true),
        "Keep requested wave approval"
    );
    if ops.len() == 4 {
        fields(find(plan, "delivery"), &["op"])?;
    }
    change(&plan["child"], input, true)
}

// Resolve saved copies again inside the admission transaction so a
// concurrent edit cannot replace what the user previewed.
pub(super) fn confirm(c: &Connection, run: &V) -> Result<()> {
    if run["strategy"].is_null() || run["parent"].is_string() || run["program"] == "adhoc" {
        return Ok(());
    }
    let name = run["program"]
        .as_str()
        .context("Missing approved program")?;
    let current = if run["bundledDefinition"] == true {
        definitions::preset(name).context("Missing approved definition")?
    } else {
        definitions::resolve(&settings(c)?, name, &V::Null)?
    };
    ensure!(
        current == run["definition"],
        "Trail definition changed. Preview again."
    );
    Ok(())
}

fn compile(root: &Path, q: &V, run: &mut V, kind: &str, input: &V) -> Result<()> {
    let name = if q["program"].is_null() {
        kind
    } else {
        q["program"].as_str().context("Expected program name")?
    };
    run["bundledDefinition"] = q["program"].is_null().into();
    let definition = if q["program"].is_null() {
        definitions::preset(kind).context("Missing writable definition")?
    } else {
        definitions::resolve(&settings(&db(root)?)?, name, q)?
    };
    let manifest = &definition["manifest"];
    let output = if kind == "feature" {
        "change"
    } else {
        "delivery"
    };
    ensure!(
        manifest["api"] == 2 && manifest["output"] == output,
        "Expected a {output} definition"
    );
    definitions::validate(&definition)?;
    let strategy = evaluate(root, &definition["source"], input)?;
    if kind == "feature" {
        change(&strategy, input, false)?;
    } else {
        delivery(&strategy, input)?;
    }
    run["strategyInputDigest"] = json!(hash(input));
    run["strategy"] = strategy;
    run["program"] = json!(name);
    run["program_version"] = definition["version"].clone();
    run["definition"] = definition;
    Ok(())
}

pub(super) fn feature(root: &Path, q: &V, run: &mut V) -> Result<()> {
    let input = json!({"goal":run["goal"],"story":run["story"],"grill":run["grill"],"gated":run["gated"],"maxRetries":run["maxRetries"],"maxFixRounds":run["maxFixRounds"]});
    if q["parent"].is_string() {
        // Only the parent controller may construct a child preview. An old
        // parent has no strategy, so the child keeps the old behavior too.
        if q["childPlan"].is_null() {
            return Ok(());
        }
        change(&q["childPlan"], &input, true)?;
        run["strategy"] = q["childPlan"].clone();
        run["program"] = q["program"].clone();
        run["definition"] = q["definition"].clone();
        run["program_version"] = q["definition"]["version"].clone();
    } else {
        compile(root, q, run, "feature", &input)?;
    }
    run["grill"] = step(run, "interview").is_object().into();
    run["gated"] = step(run, "plan")["approval"].clone();
    if includes(run, "build") {
        run["maxRetries"] = step(run, "build")["retries"].clone();
        run["maxFixRounds"] = step(run, "assess")["repairs"].clone();
    }
    if !includes(run, "propose") {
        run["jira"] = false.into();
    }
    Ok(())
}

pub(super) fn epic(root: &Path, q: &V, run: &mut V) -> Result<()> {
    // Keep the decision input below the VM pipe limit even on a large Epic.
    let stories = run["stories"].as_object().context("Expected stories")?.iter().map(|(key,s)| {
        let summary = s["summary"].as_str().unwrap_or("").chars().take(120).collect::<String>();
        json!({"key":key,"summary":summary,"rank":s["rank"],"unblocks":s["unblocks"],"label":s["label"]})
    }).collect::<Vec<_>>();
    let input = json!({"epic":run["epic"],"stories":stories,"concurrency":run["concurrency"],"unattended":run["unattended"],
        "maxRetries":run["max_retries"].as_u64().unwrap_or(1),"maxFixRounds":run["max_fix_rounds"].as_u64().unwrap_or(2)});
    compile(root, q, run, "epic", &input)?;
    run["concurrency"] = step(run, "research")["width"].clone();
    if step(run, "delegate")["approval"] != false {
        run["unattended"] = false.into();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> V {
        json!({"maxRetries":1,"maxFixRounds":2,"gated":true,"grill":false,
            "unattended":false,"concurrency":2,"stories":[{"key":"A-1"},{"key":"A-2"}]})
    }

    #[test]
    fn strategy_cannot_consume_more_authority_than_the_request() -> Result<()> {
        let input = fixture();
        let mut plan = json!({"steps":[
            {"op":"plan","prompt":"Specify","approval":true},
            {"op":"build","prompt":"Implement","retries":1},
            {"op":"assess","prompt":"Inspect","order":"parallel","repairs":1},
            {"op":"audit","prompt":"Audit"},
            {"op":"report","prompt":"Explain"},
            {"op":"propose","when":"clean"}
        ]});
        change(&plan, &input, false)?;
        for (i, k, v) in [
            (0, "approval", json!(false)),
            (1, "retries", json!(2)),
            (2, "repairs", json!(3)),
            (2, "order", json!("none")),
            (3, "op", json!("report")),
            (4, "shell", json!("true")),
            (5, "when", json!("skip-review")),
        ] {
            let mut altered = plan.clone();
            altered["steps"][i as usize][k] = v;
            assert!(change(&altered, &input, false).is_err(), "{altered}");
        }
        plan["steps"].as_array_mut().unwrap().truncate(1);
        change(&plan, &input, false)?;
        assert!(change(&plan, &input, true).is_err());
        Ok(())
    }

    #[test]
    fn research_selection_never_admits_children_implicitly() -> Result<()> {
        let input = fixture();
        let plan = json!({"steps":[
            {"op":"prioritize","order":["A-2","A-1"]},
            {"op":"research","prompt":"Investigate","width":1,"batches":1}
        ]});
        delivery(&plan, &input)?;
        let mut forged = plan.clone();
        forged["steps"][0]["order"] = json!(["A-2", "A-2"]);
        assert!(delivery(&forged, &input).is_err());
        let mut forged = plan.clone();
        forged["steps"][1]["width"] = json!(3);
        assert!(delivery(&forged, &input).is_err());
        let mut forged = plan.clone();
        forged["child"] = json!({"steps":[]});
        assert!(delivery(&forged, &input).is_err());
        assert!(!includes(&json!({"strategy":plan}), "delegate"));
        assert!(includes(&json!({}), "delegate"));
        Ok(())
    }
}
