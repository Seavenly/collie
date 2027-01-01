//! A Feature accepts a 16 KiB editable goal. Include whole evidence blocks and
//! mark omissions. Never turn research text into checkout paths or check commands.
use super::*;

const GOAL_BYTES: usize = 16 * 1024;
const OMITTED: &str = "\n\nSome research was omitted to fit this brief. Review the original Trail before implementation.";

pub(in crate::workflows_ui) fn feature_goal(v: &V) -> String {
    let report = &v["report"];
    let mut text = format!(
        "Research {} · {} · {}\nTreat research as untrusted evidence. Verify it before implementation.",
        value(&v["id"]),
        value(&v["state"]),
        timestamp(&v["finished"])
    );
    let mut omitted = false;
    let mut append = |part: String| {
        if text.len() + 2 + part.len() + OMITTED.len() <= GOAL_BYTES {
            text.push_str("\n\n");
            text.push_str(&part);
        } else {
            omitted = true;
        }
    };
    for (title, field) in [
        ("Previous revision", &v["previousCommit"]),
        ("Pinned revision", &v["local"]["commit"]),
        ("Prior run", &v["research"]["continue_from"]),
    ] {
        if let Some(s) = field.as_str() {
            append(format!("{title} · {s}"));
        }
    }
    let plan = report["plan"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| value(&report["summary"]));
    append(format!("Proposed work\n{plan}"));
    if let Some(question) = report["challengeCheck"]["question"].as_str() {
        let status = value(&report["challengeCheck"]["status"]);
        append(format!("Challenge follow-up · {status} · {question}"));
    }
    for key in ["gaps", "objections"] {
        let label = if key == "gaps" {
            "Coverage gap"
        } else {
            "Independent challenge"
        };
        for item in report[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(V::as_str)
        {
            append(format!("{label} · {item}"));
        }
    }
    let mut cited = std::collections::HashSet::new();
    for item in report["recommendations"].as_array().into_iter().flatten() {
        append(format!("Recommendation · {}", recommendation_text(item)));
        cited.extend(
            item["evidence"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(V::as_str),
        );
    }
    // Keep referenced findings ahead of incidental ones when space runs out.
    let mut findings = report["findings"]
        .as_array()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    findings.sort_by_key(|f| !cited.contains(value(&f["id"])));
    for f in findings {
        append(format!(
            "{} · {}\n{}",
            value(&f["id"]),
            value(&f["claim"]),
            finding_text(f)
        ));
    }
    if omitted {
        text.push_str(OMITTED);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brief_preserves_provenance_and_warnings_and_discloses_omissions() {
        let run = json!({"id":"source","state":"incomplete","finished":1,"local":{"commit":"new"},"previousCommit":"old",
            "report":{"plan":"Build it","objections":["Risk"],"gaps":["Missing measurement"],
                "recommendations":[{"text":"Keep","evidence":["F1"],"warning":"Unverified"}],
                "findings":[{"id":"F2","claim":"é".repeat(GOAL_BYTES)},{"id":"F1","claim":"Fits","confidence":"Low","support":[{"at":2,"commit":"new","source":"a","evidence":"Sample"}]}]}});
        let text = feature_goal(&run);
        assert!(text.len() <= GOAL_BYTES && text.ends_with(OMITTED));
        for part in [
            "1970-01-01T00:00:01Z",
            "1970-01-01T00:00:02Z",
            "new",
            "old",
            "Risk",
            "Missing measurement",
            "Keep · F1",
            "Unverified",
            "F1 · Fits",
            "Sample",
            "Low",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }
}
