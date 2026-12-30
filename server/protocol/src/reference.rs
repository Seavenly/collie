//! A portable reference names a host, never a network address or credential.
use crate::report_link::ReportLink;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

pub fn valid_host(value: &str) -> bool {
    value.len() == 4
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

#[derive(Debug, PartialEq, Eq)]
pub enum Entity<'a> {
    Agent(&'a str),
    Terminal(&'a str, &'a str),
    TrailReport(&'a str),
    Trail(&'a str, Option<String>),
    Decision(&'a str),
    Inbox(&'a str),
    Epic(&'a str),
    Report(ReportLink<'a>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Reference<'a> {
    pub host: &'a str,
    pub entity: Entity<'a>,
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn id(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

fn encode(key: &str) -> String {
    const SAFE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_');
    utf8_percent_encode(key, SAFE).to_string()
}

impl<'a> Reference<'a> {
    pub fn parse(url: &'a str) -> Option<Self> {
        if url.len() > 4096 {
            return None;
        }
        let (host, path) = url.strip_prefix("collie://")?.split_once('/')?;
        if !valid_host(host) {
            return None;
        }
        let (kind, value) = path.split_once('/')?;
        use Entity::*;
        let entity = match kind {
            "agent" if value.len() == 32 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Agent(value)
            }
            "terminal" => {
                let (s, b) = value.split_once('/')?;
                if !uuid(s) || !uuid(b) {
                    return None;
                }
                Terminal(s, b)
            }
            "inbox" if value.len() == 32 && value.bytes().all(|c| c.is_ascii_hexdigit()) => {
                Inbox(value)
            }
            "decision" if id(value) => Decision(value),
            "epic" if id(value) => Epic(value),
            "report" => Report(ReportLink::parse(url)?),
            "trail" => {
                let (run, step) = if let Some((run, key)) = value.split_once("/step/") {
                    let decoded = percent_decode_str(key).decode_utf8().ok()?;
                    if decoded.is_empty()
                        || decoded.chars().any(char::is_control)
                        || encode(&decoded) != key
                    {
                        return None;
                    }
                    (run, Some(decoded.into_owned()))
                } else if let Some(run) = value.strip_suffix("/report") {
                    return uuid(run).then_some(Self {
                        host,
                        entity: TrailReport(run),
                    });
                } else {
                    (value, None)
                };
                if !id(run) {
                    return None;
                }
                Trail(run, step)
            }
            _ => return None,
        };
        Some(Self { host, entity })
    }
}

impl Entity<'_> {
    pub fn url(&self, host: &str) -> Option<String> {
        use Entity::*;
        let path = match self {
            Agent(id) => format!("agent/{id}"),
            Terminal(s, b) => format!("terminal/{s}/{b}"),
            Inbox(id) => format!("inbox/{id}"),
            Decision(id) => format!("decision/{id}"),
            Epic(key) => format!("epic/{key}"),
            TrailReport(id) => format!("trail/{id}/report"),
            Trail(id, None) => format!("trail/{id}"),
            Trail(id, Some(key)) => format!("trail/{id}/step/{}", encode(key)),
            Report(link) => link.address().strip_prefix("collie://")?.to_owned(),
        };
        let url = format!("collie://{host}/{path}");
        (Reference::parse(&url)?.entity == *self).then_some(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        let uuid = "aabbbccc-0000-1111-2222-333344445555";
        for entity in [
            Entity::Agent("0123456789abcdef0123456789abcdef"),
            Entity::Terminal(uuid, uuid),
            Entity::Decision("a01"),
            Entity::Inbox("0123456789abcdef0123456789abcdef"),
            Entity::Epic("DEV-123"),
            Entity::TrailReport(uuid),
            Entity::Trail(uuid, Some("report".into())),
            Entity::Trail("feature-123", None),
            Entity::Trail("feature-123", Some("a/b:# 1.α".into())),
            Entity::Report(
                ReportLink::new(&"a".repeat(48), Some("nested/p.html"))
                    .unwrap()
                    .with_section("hi")
                    .unwrap(),
            ),
        ] {
            let url = entity.url("a3b4").unwrap();
            assert_eq!(
                Reference::parse(&url),
                Some(Reference {
                    host: "a3b4",
                    entity
                })
            );
        }
        for url in [
            "collie://host:1/trail/a",
            "collie://a/agent/12",
            "collie://abcd/agent/abc",
            "collie://abcd/trail/../x",
            "collie://abcd/trail/a/step/%00",
            "collie://abcd/trail/a/step/x%",
            "collie://abcd/terminal/a/b",
            "collie://abcd/trail/x?delete",
        ] {
            assert!(Reference::parse(url).is_none());
        }
    }
}
