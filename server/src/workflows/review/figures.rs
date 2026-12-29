//! Retained timing data from earlier Trails formats and literal code excerpts.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

struct Row<'a> {
    label: &'a str,
    interval: Option<(u32, u32)>,
}

fn interval(value: &str) -> Option<(u32, u32)> {
    let (from, to) = value.split_once(['-', '–'])?;
    let (from, to) = (from.parse().ok()?, to.parse().ok()?);
    (from < to && to <= 86_400_000).then_some((from, to))
}

// Older reports sometimes enumerate named time windows in both columns.
// Require two explicit, comma-separated intervals per side. Never infer
// durations from isolated measurements or a historical reference in prose.
fn windows(source: &str) -> Option<Vec<Row<'_>>> {
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:^|[:,])\s*([\w -]{1,60}?)\s+([0-9]+[-–][0-9]+)\s*ms\b").unwrap()
    });
    let rows: Vec<_> = RANGE
        .captures_iter(source)
        .map(|m| {
            Some(Row {
                label: m.get(1)?.as_str().trim(),
                interval: Some(interval(&m[2])?),
            })
        })
        .collect::<Option<_>>()?;
    (rows.len() >= 2).then_some(rows)
}

fn pair(item: &V) -> Option<[Vec<Row<'_>>; 2]> {
    let mut pair = [vec![], vec![]];
    if let Some(data) = item.get("diagram") {
        for entry in data.as_array()? {
            let side = match text(&entry["side"]) {
                "before" => 0,
                "after" => 1,
                _ => return None,
            };
            let label = text(&entry["label"]).trim();
            let span = entry["interval_ms"].as_str()?;
            pair[side].push(Row {
                label,
                interval: if span.is_empty() {
                    None
                } else {
                    Some(interval(span)?)
                },
            });
        }
    } else {
        pair = [
            windows(text(&item["before"]))?,
            windows(text(&item["after"]))?,
        ];
    }
    if pair.iter().any(|side| !(1..=6).contains(&side.len())) {
        return None;
    }
    let timed = pair[0][0].interval.is_some();
    pair.iter()
        .flatten()
        .all(|r| r.interval.is_some() == timed && (1..=60).contains(&r.label.chars().count()))
        .then_some(pair)
}

pub(in crate::workflows::review) fn diagram(item: &V, n: usize) -> Option<String> {
    let pair = pair(item)?;
    let limit = pair
        .iter()
        .flatten()
        .filter_map(|r| r.interval.map(|(_, end)| end))
        .max();
    let title = if limit.is_some() {
        "Timing comparison"
    } else {
        "How the flow changes"
    };
    let mut out = format!(
        r##"<figure><figcaption><a href="#topic-{n}">{title} · Change {n}</a> {}</figcaption>"##,
        esc(text(&item["title"]))
    );
    for (side, rows) in ["Before", "After"].into_iter().zip(pair) {
        let class = if limit.is_some() { "timeline" } else { "flow" };
        write!(out, r#"<div class="{class}"><b>{side}</b><ol>"#).ok()?;
        for row in rows {
            let label = esc(row.label);
            if let (Some((from, to)), Some(max)) = (row.interval, limit) {
                let scale = 100. / f64::from(max);
                write!(out,r#"<li><span>{label}</span><i aria-hidden="true"><i style="margin-left:{:.3}%;width:{:.3}%"></i></i><small>{from}–{to} ms</small></li>"#,scale*f64::from(from),scale*f64::from(to-from)).ok()?;
            } else {
                write!(out, "<li>{label}</li>").ok()?;
            }
        }
        out.push_str("</ol></div>");
    }
    out.push_str("</figure>");
    Some(out)
}

// Only paired inline code spans get markup. Escape both the code and prose.
pub(super) fn inline(mut source: &str) -> String {
    let mut html = String::new();
    while let Some((plain, rest)) = source.split_once('\x60')
        && let Some((code, tail)) = rest.split_once('\x60')
    {
        html.push_str(&esc(plain));
        html.push_str("<code>");
        html.push_str(&esc(code));
        html.push_str("</code>");
        source = tail;
    }
    html.push_str(&esc(source));
    html
}

pub(super) fn excerpt(html: &mut String, context: &str) -> Result<()> {
    static LINE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(>?\s*\d+\s)([+ -]?)(.*)$").unwrap());
    html.push_str(r#"<pre class="excerpt"><code>"#);
    for line in context.lines() {
        if let Some(m) = LINE.captures(line) {
            let class = if line.starts_with('>') {
                "focus"
            } else {
                match &m[2] {
                    "+" => "added",
                    "-" => "removed",
                    _ => "",
                }
            };
            write!(
                html,
                r#"<span class="{class}"><small>{}</small><b>{}</b>{}</span>"#,
                esc(&m[1]),
                esc(&m[2]),
                esc(&m[3])
            )?;
        } else {
            write!(html, "<span>{}</span>", esc(line))?;
        }
    }
    html.push_str("</code></pre>");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_requires_explicit_windows_and_a_shared_scale() {
        let mut item = json!({"before":"Old: fade 0-400 ms, slide 100-300 ms.","after":"New: fade 0-250 ms, slide 50-250 ms."});
        let chart = diagram(&item, 1).unwrap();
        assert!(chart.contains("margin-left:12.500%;width:50.000%"));
        item["after"] = json!("It could take 100-300 ms.");
        assert!(diagram(&item, 1).is_none());
    }
    #[test]
    fn diagrams_escape_labels_and_drop_invalid_data() {
        let mut item = json!({"diagram":[{"label":"<script>","interval_ms":"","side":"before"},{"label":"result","interval_ms":"","side":"after"}]});
        assert!(diagram(&item, 1).unwrap().contains("&lt;script&gt;"));
        for invalid in ["30-20", "0-30", "0-30;display:none", "0-9999999999"] {
            item["diagram"][0]["interval_ms"] = json!(invalid);
            assert!(diagram(&item, 1).is_none());
        }
    }
}
