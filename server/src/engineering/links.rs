//! Match search evidence before deriving the more permissive coverage key.
//! Keep path bytes as supplied, even for dot segments and percent escapes.
use regex::Regex;
use std::sync::LazyLock;
use url::form_urlencoded;

static HOST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[a-z0-9.-]+\.[a-z]{2,}$").unwrap());
static VIDEO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/(?:shorts|live|embed)/([A-Za-z0-9_-]{11})$").unwrap());
static EPISODE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^/episode/[A-Za-z0-9]{22}/?$").unwrap());
static RELEASE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^rex-(?:server|mac|ios|windows|android)-[0-9]+(?:-[0-9]+){2}(?:-preview-[0-9]+)?$")
        .unwrap()
});
static REVISION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^rune-(?:pr-[1-9][0-9]*|[0-9a-f]{40})$").unwrap());
static PAPER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^arxiv\.org/(?:abs|pdf|html)/([0-9]{4}\.[0-9]{4,5}(?:v[0-9]+)?)(?:\.pdf)?\?")
        .unwrap()
});
static SHOW: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/id([0-9]+)$").unwrap());

// Match the legacy quote_plus encoding for saved keys (including * and ~).
fn quote(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('*', "%2A")
        .replace("%7E", "~")
}

pub(super) fn canonical(raw: &str) -> Option<String> {
    if raw
        .chars()
        .any(|c| c.is_whitespace() || c < ' ' || c == '\\')
    {
        return None;
    }
    let address = raw.strip_prefix("https://")?.split('#').next()?;
    let (address, query) = address.split_once('?').unwrap_or((address, ""));
    let (domain, path) = address.split_at(address.find('/').unwrap_or(address.len()));
    let host = domain.to_ascii_lowercase();
    if !HOST.is_match(&host) {
        return None;
    }
    let spotify = host == "open.spotify.com" && EPISODE.is_match(path);
    let mut args = form_urlencoded::parse(query.as_bytes())
        .filter(|(k, v)| {
            let k = k.to_ascii_lowercase();
            !v.is_empty()
                && !k.starts_with("utm_")
                && !matches!(k.as_str(), "fbclid" | "gclid" | "ref_src")
                && !(spotify && matches!(k.as_str(), "si" | "t"))
        })
        .collect::<Vec<_>>();
    args.sort();
    let path = path.trim_end_matches('/');
    if matches!(
        host.as_str(),
        "youtu.be" | "youtube.com" | "www.youtube.com" | "m.youtube.com"
    ) {
        let video = if host == "youtu.be" {
            path.strip_prefix('/')
        } else if path == "/watch" {
            args.iter()
                .rev()
                .find(|(key, _)| key == "v")
                .map(|(_, v)| v.as_ref())
        } else {
            VIDEO
                .captures(path)
                .and_then(|c| c.get(1))
                .map(|m| m.as_str())
        };
        if let Some(v) = video
            && v.len() == 11
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Some(format!("youtube.com/watch?v={v}"));
        }
    }
    let query = args
        .iter()
        .map(|(k, v)| format!("{}={}", quote(k), quote(v)))
        .collect::<Vec<_>>()
        .join("&");
    Some(format!(
        "{}{path}?{query}",
        host.strip_prefix("www.").unwrap_or(&host)
    ))
}

pub(super) fn storage(url: String, event: &str) -> String {
    if url.split('?').next() == Some("superlogical.com/rex/changelog") && RELEASE.is_match(event) {
        return format!("release:{event}");
    }
    if matches!(
        url.as_str(),
        "github.com/anomalyco/rune/blob/dev/CHANGELOG.md?"
            | "github.com/anomalyco/rune/blob/main/CHANGELOG.md?"
            | "raw.githubusercontent.com/anomalyco/rune/dev/CHANGELOG.md?"
    ) && REVISION.is_match(event)
    {
        return format!("revision:{event}");
    }
    url
}

pub(super) fn coverage(url: &str) -> String {
    if let Some(c) = PAPER.captures(url) {
        return format!("arxiv:{}", &c[1]);
    }
    if url.starts_with("podcasts.apple.com/")
        && let Some((path, query)) = url.split_once('?')
        && let Some(show) = SHOW.captures(path)
    {
        let mut episodes = form_urlencoded::parse(query.as_bytes()).filter(|(k, _)| k == "i");
        if let Some((_, episode)) = episodes.next()
            && episodes.next().is_none()
            && !episode.is_empty()
            && episode.bytes().all(|b| b.is_ascii_digit())
        {
            return format!("apple:{}:{episode}", &show[1]);
        }
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_keys_retain_identity_and_match_existing_query_encoding() {
        let key =
            canonical("https://WWW.Example.org/a/?utm_medium=x&ref_src=a&b=~*&a=b+c&empty=#end");
        assert_eq!(key.as_deref(), Some("example.org/a?a=b+c&b=~%2A"));
        for url in [
            "file:///tmp/notes",
            "https://user@example.org",
            "https://host.org:443",
            "https://ex ample.org",
            "https://example.org/a\n",
            "https://a.org\\x",
        ] {
            assert!(canonical(url).is_none());
        }
        assert_eq!(
            canonical("https://youtu.be/0123456789a?t=20"),
            canonical("https://m.youtube.com/live/0123456789a")
        );
        assert_eq!(
            canonical("https://open.spotify.com/episode/0123456789abcdefghijAB?si=a&t=5"),
            canonical("https://open.spotify.com/episode/0123456789abcdefghijAB")
        );
        assert_ne!(
            canonical("https://example.org?t=1"),
            canonical("https://example.org?t=2")
        );
    }

    #[test]
    fn coverage_aliases_cannot_verify_a_different_source() {
        let paper = "arxiv.org/abs/2611.12345v1?";
        let pdf = "arxiv.org/pdf/2611.12345v1.pdf?";
        assert_eq!(coverage(paper), coverage(pdf));
        assert_ne!(coverage(paper), coverage("arxiv.org/html/2611.12345v2?"));
        assert_eq!(
            coverage("podcasts.apple.com/us/podcast/a/id123?i=456&t=95"),
            coverage("podcasts.apple.com/gb/podcast/b/id123?i=456")
        );
        assert_ne!(
            coverage("podcasts.apple.com/us/podcast/a/id123?i=456"),
            coverage("podcasts.apple.com/us/podcast/a/id123?i=457")
        );
        assert_eq!(
            storage(
                "github.com/anomalyco/rune/blob/dev/CHANGELOG.md?".into(),
                "rune-pr-121"
            ),
            "revision:rune-pr-121"
        );
        assert_eq!(
            storage("example.org/rex/changelog?".into(), "rex-server-1-0-1"),
            "example.org/rex/changelog?"
        );
    }
}
