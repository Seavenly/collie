//! A report teaser is plain text. Scripts, styles, iframes and arbitrary
//! addresses never enter the native renderer. Images require a separate tap.
use super::*;
use crate::server_api::Report;

#[derive(Default)]
pub struct Teaser {
    pub title: String,
    pub summary: String,
    pub figure: Option<String>,
}

fn image_path(path: &str) -> bool {
    path.len() <= 200
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with('.')
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        })
        && [".png", ".jpg", ".jpeg"]
            .iter()
            .any(|ext| path.to_ascii_lowercase().ends_with(ext))
}

fn teaser(html: &str) -> Teaser {
    let mut t = Teaser::default();
    let mut skip = None;
    let mut section = "";
    let mut buffer = String::new();
    for block in html.split('<').skip(1) {
        let Some((tag, body)) = block.split_once('>') else {
            continue;
        };
        let tag = tag.trim();
        let name = tag
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if let Some(end) = &skip {
            if &name == end {
                skip = None;
            }
            continue;
        }
        match name.as_str() {
            "style" | "script" | "template" | "svg" | "noscript" => {
                skip = Some(format!("/{name}"));
                continue;
            }
            "title" | "h1" if t.title.is_empty() => {
                section = "title";
                buffer.clear();
            }
            "p" if t.summary.is_empty() => {
                section = "p";
                buffer.clear();
            }
            "/title" | "/h1" | "/p" if !section.is_empty() => {
                let limit = if section == "title" { 88 } else { 200 };
                let mut value = buffer
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .replace("&amp;", "&")
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'");
                if let Some((end, _)) = value.char_indices().nth(limit) {
                    value.truncate(end);
                    value.push('…');
                }
                if section == "title" {
                    t.title = value
                } else {
                    t.summary = value
                }
                section = "";
            }
            "img" if t.figure.is_none() => {
                t.figure = tag
                    .split_whitespace()
                    .filter_map(|p| p.strip_prefix("src="))
                    .map(|p| p.trim_matches(&['\'', '"'][..]))
                    .find(|p| image_path(p))
                    .map(str::to_owned);
            }
            _ => {}
        }
        if !section.is_empty() && buffer.len() < 4096 {
            buffer.push_str(body);
        }
    }
    t
}

impl Worker {
    pub fn chat_report(&self, r: &Report) -> Result<Pending<Teaser>> {
        let url = self
            .report_url(r)
            .ok_or_else(|| anyhow::anyhow!("Unknown report"))?;
        request(self.client_for(server_of(&r.id))?, url, None, |mut r| {
            use std::io::Read;
            let mut data = Vec::new();
            r.body_mut()
                .as_reader()
                .take(128 * 1024)
                .read_to_end(&mut data)?;
            Ok(teaser(&String::from_utf8_lossy(&data)))
        })
    }
    #[cfg(feature = "client")]
    pub fn chat_figure(
        &self,
        r: &Report,
        path: &str,
    ) -> Result<Pending<crate::worker::download::Content>> {
        ensure!(image_path(path));
        let url = self
            .report_url(r)
            .ok_or_else(|| anyhow::anyhow!("Unknown report"))?;
        let url = format!("{}{path}", url.trim_end_matches("index.html"));
        request(self.client_for(server_of(&r.id))?, url, None, |mut r| {
            let data = r
                .body_mut()
                .with_config()
                .limit(4 * 1024 * 1024)
                .read_to_vec()?;
            crate::worker::download::decode(&data)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_local_report_figures_and_plain_text() {
        let result = teaser(
            r#"<title>Results</title><script><p>secret</p></script><p>One <b>change</b>.</p><img src="https://example.com/a.png"><img src="plots/test.png">"#,
        );
        assert_eq!(result.title, "Results");
        assert_eq!(result.summary, "One change.");
        assert_eq!(result.figure.as_deref(), Some("plots/test.png"));
        for path in [
            "../secret.png",
            "%2fetc.jpg",
            "a?b.png",
            "//remote.png",
            "data:x.jpg",
        ] {
            assert!(!image_path(path));
        }
    }
}
