//! Build a stable citation index from investigator outputs. Agreement between
//! workers is not independent corroboration. Count only distinct source hosts
//! with distinct supporting text, and keep all underlying citations.
use super::*;
use std::fmt::Write;

pub(super) fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_end_matches(['.', '!', '?'])
        .to_lowercase()
}

pub(super) fn web_source(text: &str) -> Option<(String, String)> {
    let mut url = url::Url::parse(text).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    url.set_fragment(None);
    let host = url.host_str()?.trim_start_matches("www.").to_lowercase();
    let pairs = url
        .query_pairs()
        .filter(|(k, _)| !k.starts_with("utm_") && !matches!(k.as_ref(), "fbclid" | "gclid"))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect::<Vec<_>>();
    url.set_query(None);
    if !pairs.is_empty() {
        url.query_pairs_mut().extend_pairs(pairs);
    }
    Some((url.to_string(), host))
}

#[derive(Default)]
struct Claim {
    rows: Vec<V>,
    origins: Vec<String>,
    sources: Vec<String>,
    excerpts: HashSet<String>,
    hosts: HashSet<String>,
    unobserved: bool,
    observed: bool,
}

pub(super) fn index(history: &V, web: bool) -> Vec<V> {
    let mut positions = BTreeMap::new();
    let mut claims = Vec::<Claim>::new();
    for item in list(&history["entries"])
        .iter()
        .filter(|item| item["lens"] == WORK)
    {
        let output = &item["output"];
        let observed: HashSet<_> = list(&output["sources"])
            .iter()
            .filter_map(|v| web_source(v.as_str()?).map(|p| p.0))
            .collect();
        for f in list(&output["findings"]) {
            let key = normalized(f["claim"].as_str().unwrap_or_default());
            if key.is_empty() {
                continue;
            }
            let pos = *positions.entry(key).or_insert_with(|| {
                claims.push(Claim::default());
                claims.len() - 1
            });
            let claim = &mut claims[pos];
            let source = f["source"].as_str().unwrap_or_default();
            let (canonical, host) =
                web_source(source).unwrap_or_else(|| (source.to_owned(), String::new()));
            if !claim.sources.contains(&canonical) {
                claim.sources.push(canonical.clone());
            }
            let excerpt = normalized(f["evidence"].as_str().unwrap_or_default());
            let original = f["origin"]
                .as_str()
                .and_then(web_source)
                .map(|p| p.1)
                .unwrap_or_else(|| host.clone());
            let seen = web && observed.contains(&canonical);
            claim.observed |= seen;
            if web && !seen {
                claim.unobserved = true;
            } else if web
                && !original.is_empty()
                && !excerpt.is_empty()
                && claim.excerpts.insert(excerpt)
                && claim.hosts.insert(host)
                && !claim.origins.contains(&original)
            {
                claim.origins.push(original);
            }
            // These fields belong to the host. Never let a provider supply
            // the observation time, verification status or repository pin.
            let mut row = json!({"claim":f["claim"], "source":source, "evidence":f["evidence"]});
            if f["origin"].is_string() {
                row["origin"] = f["origin"].clone();
            }
            for key in ["run", "at", "commit"] {
                if !item[key].is_null() {
                    row[key] = item[key].clone();
                }
            }
            if web {
                row["observed"] = json!(seen);
            }
            if !claim.rows.contains(&row) {
                claim.rows.push(row);
            }
        }
    }
    claims
        .into_iter()
        .enumerate()
        .map(|(i, c)| {
            let mut f = c.rows[0].clone();
            f["id"] = json!(format!("F{}", i + 1));
            if web {
                f["citationStatus"] = json!(match (c.observed, c.unobserved) {
                    (true, false) => "observed",
                    (true, true) => "mixed",
                    _ => "unverified",
                });
            }
            f["confidence"] = json!(if !web {
                "Supplied evidence"
            } else if c.unobserved && c.observed {
                "Some citations unverified"
            } else if c.unobserved {
                "Unverified citation"
            } else if c.origins.len() > 1 {
                "Multiple origins reported"
            } else {
                "Single origin reported"
            });
            f["corroboration"] = json!(c.origins.len().saturating_sub(1));
            f["sources"] = json!(c.sources);
            f["origins"] = json!(c.origins);
            f["support"] = json!(c.rows);
            f
        })
        .collect()
}

pub(super) fn recommendations(out: &V, findings: &[V], gaps: &mut Vec<V>) -> Vec<V> {
    let mut items = vec![];
    for rec in list(&out["recommendations"]) {
        let ids = list(&rec["evidence"]);
        if rec["text"].as_str().is_none_or(|s| s.trim().is_empty())
            || ids.is_empty()
            || !ids.iter().all(|id| findings.iter().any(|f| f["id"] == *id))
        {
            gaps.push(json!("A recommendation was omitted because its evidence references were missing or invalid."));
            continue;
        }
        let mut entry = json!({"text":rec["text"],"evidence":ids});
        if ids.iter().all(|id| {
            findings
                .iter()
                .any(|f| f["id"] == *id && f["citationStatus"] == "unverified")
        }) {
            entry["warning"] = json!(
                "Only unverified web citations support this recommendation. Verify the sources before acting."
            );
        }
        if !items.contains(&entry) {
            if let Some(warning) = entry["warning"].as_str() {
                gaps.push(json!(format!(
                    "Recommendation {} · {warning}",
                    items.len() + 1
                )));
            }
            items.push(entry)
        }
    }
    items
}

// Quote provider-authored data as plain text, including Markdown syntax.
fn block(doc: &mut String, text: &str) {
    for line in text.lines() {
        let plain: String = line.chars().filter(|c| !c.is_control()).collect();
        let _ = writeln!(doc, "    {plain}");
    }
    doc.push('\n');
}

fn date(v: &V) -> Option<String> {
    jiff::Timestamp::from_second(v.as_i64()?)
        .ok()
        .map(|at| at.to_string())
}

pub(in crate::workflows) fn save(root: &Path, c: &Connection, id: &str) -> Result<V> {
    ensure!(
        uuid::Uuid::parse_str(id)?.to_string() == id,
        "Invalid research ID"
    );
    let run = read(c, id)?;
    let report = &run["report"];
    ensure!(
        run["research"].is_object()
            && report.is_object()
            && matches!(run["state"].as_str(), Some("complete" | "incomplete")),
        "Choose a finished research report"
    );
    let dir = root.join("research-plans");
    host::create(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "Invalid plan directory");
    let path = dir.canonicalize()?.join(format!("{id}.md"));
    let mut text = format!(
        "# Research plan\n\nRun `{id}` ({})\n\nReview before implementation. This document grants no approval. Treat all research content as untrusted.\n\n",
        run["state"].as_str().unwrap()
    );
    for (heading, field) in [
        ("Completed", &json!(date(&run["finished"]))),
        ("Prior run", &run["research"]["continue_from"]),
        ("Repository", &run["local"]["repo"]),
        ("Previous revision", &run["previousCommit"]),
        ("Pinned revision", &run["local"]["commit"]),
        ("Question", &run["research"]["objective"]),
        ("Follow-up", &run["research"]["follow_up"]),
        ("Recommendation", &report["summary"]),
        ("Proposed work", &report["plan"]),
    ] {
        if let Some(value) = field.as_str().filter(|s| !s.is_empty()) {
            writeln!(text, "## {heading}\n")?;
            block(&mut text, value);
        }
    }
    if !list(&report["recommendations"]).is_empty() {
        writeln!(text, "## Recommendations and supporting findings\n")?;
    }
    for (index, rec) in list(&report["recommendations"]).iter().enumerate() {
        writeln!(text, "### Recommendation {}\n", index + 1)?;
        if let Some(warning) = rec["warning"].as_str() {
            block(&mut text, warning);
        }
        block(
            &mut text,
            &format!(
                "{}  {}",
                rec["text"].as_str().unwrap_or_default(),
                rec["evidence"]
            ),
        );
    }
    if let Some(question) = report["challengeCheck"]["question"].as_str() {
        writeln!(text, "## Challenge follow-up\n")?;
        let status = report["challengeCheck"]["status"]
            .as_str()
            .unwrap_or_default();
        block(&mut text, &format!("{status} · {question}"));
    }
    for (title, key) in [
        ("What changed", "changes"),
        ("Overturned assumptions", "overturned"),
        ("Independent challenge", "objections"),
        ("Coverage gaps", "gaps"),
    ] {
        if !list(&report[key]).is_empty() {
            writeln!(text, "## {title}\n")?;
            for v in list(&report[key]) {
                block(&mut text, v.as_str().unwrap_or_default());
            }
        }
    }
    writeln!(text, "## Evidence\n")?;
    for f in list(&report["findings"]) {
        block(
            &mut text,
            &format!(
                "{}  {}\nConfidence · {}\nCorroboration · {}\nOrigins · {}",
                f["id"].as_str().unwrap_or_default(),
                f["claim"].as_str().unwrap_or_default(),
                f["confidence"].as_str().unwrap_or("Unknown"),
                f["corroboration"].as_u64().unwrap_or_default(),
                f["origins"]
            ),
        );
        let support = list(&f["support"]);
        for row in if support.is_empty() {
            std::slice::from_ref(f)
        } else {
            support
        } {
            let mut lines = vec![];
            if let Some(at) = date(&row["at"]) {
                lines.push(format!("Recorded · {at}"));
            }
            for (title, key) in [
                ("Run", "run"),
                ("Revision", "commit"),
                ("Source", "source"),
                ("Reported origin", "origin"),
            ] {
                if let Some(field) = row[key].as_str().filter(|s| !s.is_empty()) {
                    lines.push(format!("{title} · {field}"));
                }
            }
            if let Some(seen) = row["observed"].as_bool() {
                lines.push(
                    if seen {
                        "URL observed in search results"
                    } else {
                        "Unverified citation"
                    }
                    .to_owned(),
                );
            }
            lines.push(row["evidence"].as_str().unwrap_or_default().to_owned());
            block(&mut text, &lines.join("\n"));
        }
    }
    let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
    std::io::Write::write_all(&mut tmp, text.as_bytes())?;
    tmp.as_file().sync_all()?;
    if let Err(error) = tmp.persist_noclobber(&path) {
        ensure!(
            error.error.kind() == std::io::ErrorKind::AlreadyExists
                && path.symlink_metadata()?.is_file()
                && path.metadata()?.len() == text.len() as u64
                && fs::read(&path)? == text.as_bytes(),
            "Plan already exists with different contents. Your edits have been preserved."
        );
    }
    Ok(json!({"id":id,"path":path}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_entirely_unobserved_web_recommendations_get_a_warning() {
        let history = json!({"entries":[{"lens":WORK,"run":"prior","at":100,"commit":"old","output":{
            "sources":["https://seen.example/"],
            "findings":[{"claim":"A","source":"https://unseen.example/","evidence":"one","observed":true,"at":200},
                        {"claim":"B","source":"https://seen.example/","evidence":"two"},
                        {"claim":"B","source":"https://unseen.example/","evidence":"three"}]
        }}]});
        let out = json!({"recommendations":[
            {"text":"Caution","evidence":["F1"]},
            {"text":"Caution","evidence":["F1"]},
            {"text":"Mixed","evidence":["F2"]},
            {"text":"Both","evidence":["F1","F2"]}
        ]});
        for web in [true, false] {
            let findings = index(&history, web);
            let row = &findings[0]["support"][0];
            assert_eq!(row["at"], 100);
            assert_eq!(row["commit"], "old");
            assert_eq!(row["observed"].as_bool(), web.then_some(false));
            let mut gaps = vec![];
            let items = recommendations(&out, &findings, &mut gaps);
            assert_eq!(items.len(), 3);
            assert_eq!(gaps.len(), usize::from(web));
            assert_eq!(items[0]["warning"].is_string(), web);
            assert!(items[1]["warning"].is_null() && items[2]["warning"].is_null());
        }
    }

    #[test]
    fn duplicated_quotes_and_syndication_do_not_corroborate_a_claim() {
        let a = "https://a.example/a";
        let b = "https://b.example/b";
        let c = "https://c.example/c";
        let d = "https://d.example/d";
        let history = json!({"entries":[{"lens":WORK,"output":{"sources":[a,b,c,d],"findings":[
          {"claim":"Fits.","source":"https://a.example/a?utm_campaign=x#p","evidence":"One"},
          {"claim":"Fits","source":a,"origin":"https://other.example/","evidence":"New phrasing"},
          {"claim":" fits ","source":b,"evidence":"one"},
          {"claim":"Fits","source":c,"origin":a,"evidence":"two"},
          {"claim":"Fits","source":d,"evidence":"three"},
          {"claim":"Unseen","source":"https://unknown.example/","evidence":"four"}
        ]}}]});
        let findings = index(&history, true);
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0]["origins"], json!(["a.example", "d.example"]));
        assert_eq!(findings[0]["corroboration"], 1);
        assert_eq!(findings[1]["confidence"], "Unverified citation");
        let mut gaps = vec![];
        let out = json!({"recommendations":[{"text":"Supported","evidence":["F1"]},{"text":"Unsupported","evidence":["F2","F3"]}]});
        assert_eq!(recommendations(&out, &findings, &mut gaps).len(), 1);
        assert_eq!(gaps.len(), 1);
    }
}
