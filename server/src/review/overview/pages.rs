//! Fill gaps between the first and most recent replies. Only replace a
//! thread's original sample when every distinct comment can be accounted for.
use super::{gh, text};
use serde_json::Value;
use std::{collections::HashSet, time::Duration};
use tokio::time::{Instant, timeout_at};

pub(super) fn nodes<'a>(raw: &'a Value, key: &str) -> &'a [Value] {
    raw[key]["nodes"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn distinct(comments: &mut Vec<Value>) {
    let mut seen = HashSet::new();
    comments.retain(|c| {
        let id = text(c, "id");
        if id.is_empty() {
            seen.insert((
                String::new(),
                text(&c["author"], "login").to_lowercase(),
                text(c, "createdAt").to_owned(),
                text(c, "url").to_owned(),
            ))
        } else {
            seen.insert((id.to_owned(), String::new(), String::new(), String::new()))
        }
    });
}

pub(super) struct Thread<'a> {
    pub raw: &'a Value,
    pub comments: Vec<Value>,
}

struct Page<'a> {
    index: usize,
    id: &'a str,
    cursor: Option<String>,
    comments: Vec<Value>,
}

async fn fetch(pages: &[Page<'_>]) -> Option<Value> {
    let mut params = vec![];
    let mut fields = vec![];
    let mut args = vec![];
    for page in pages {
        let i = page.index;
        params.push(format!("$thread{i}: ID!, $cursor{i}: String"));
        fields.push(format!(
            "t{i}: node(id: $thread{i}) {{
                ... on PullRequestReviewThread {{
                    id comments(first: 30, after: $cursor{i}) {{
                        totalCount pageInfo {{ endCursor hasNextPage }}
                        nodes {{ id author {{ login __typename }} createdAt bodyText body url }}
                    }}
                }}
            }}"
        ));
        args.push(format!("thread{i}={}", page.id));
        if let Some(cursor) = &page.cursor {
            args.push(format!("cursor{i}={cursor}"));
        }
    }
    let query = format!(
        "query=query CollieReviewThreadComments({}) {{ {} }}",
        params.join(", "),
        fields.join(" ")
    );
    let mut argv = vec!["api", "graphql", "--hostname", "github.com", "-f", &query];
    for arg in &args {
        argv.extend(["-f", arg]);
    }
    let data = gh(&argv, 4).await.ok()?;
    (data["data"].is_object() && !data["errors"].as_array().is_some_and(|e| !e.is_empty()))
        .then_some(data)
}

pub(super) async fn threads(pull: &Value, start: Instant) -> (Vec<Thread<'_>>, bool) {
    let mut result = vec![];
    let mut missing = vec![];
    for (index, raw) in nodes(pull, "reviewThreads").iter().enumerate() {
        let mut comments = nodes(raw, "comments").to_vec();
        comments.extend_from_slice(nodes(raw, "recent"));
        distinct(&mut comments);
        if raw["comments"]["totalCount"]
            .as_u64()
            .is_some_and(|n| n > comments.len() as u64)
        {
            missing.push(Page {
                index,
                id: text(raw, "id"),
                cursor: None,
                comments: vec![],
            });
        }
        result.push(Thread { raw, comments });
    }
    let deadline = start + Duration::from_secs(14);
    let mut gaps = missing.len();
    for _ in 0..4 {
        if missing.is_empty() || Instant::now() >= deadline {
            break;
        }
        let Ok(Some(response)) = timeout_at(deadline, fetch(&missing)).await else {
            break;
        };
        for mut page in std::mem::take(&mut missing) {
            let raw = &response["data"][format!("t{}", page.index)];
            if raw["id"] != page.id {
                continue;
            }
            let conn = &raw["comments"];
            let info = &conn["pageInfo"];
            let (Some(total), Some(more), Some(batch)) = (
                conn["totalCount"].as_u64(),
                info["hasNextPage"].as_bool(),
                conn["nodes"].as_array(),
            ) else {
                continue;
            };
            page.comments.extend_from_slice(batch);
            if more {
                let cursor = text(info, "endCursor");
                if !batch.is_empty() && !cursor.is_empty() && Some(cursor) != page.cursor.as_deref()
                {
                    page.cursor = Some(cursor.into());
                    missing.push(page);
                }
            } else {
                distinct(&mut page.comments);
                if page.comments.len() as u64 == total {
                    result[page.index].comments = page.comments;
                    gaps -= 1;
                }
            }
        }
    }
    (result, gaps != 0)
}
