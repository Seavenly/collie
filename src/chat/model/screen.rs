//! Only expose actions advertised by the live provider menu. The footer
//! distinguishes a session change from Enter, which can change global defaults.
use super::Provider;
use collie::terminal_screen::TerminalFrame;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Menu {
    pub title: String,
    pub options: Vec<String>,
    pub selected: usize,
    pub effort: Option<String>,
    pub above: bool,
    pub below: bool,
    pub models: bool,
}

impl Menu {
    pub fn is_model_list(&self) -> bool {
        self.models || self.title == "Select model"
    }

    pub fn next(&self) -> bool {
        self.models || self.options[self.selected].starts_with("More reasoning")
    }
}

pub(super) fn prompt(provider: Provider, frame: &TerminalFrame, text: &str) -> bool {
    let marker = if provider == Provider::Codex {
        '›'
    } else {
        '❯'
    };
    let lines: Vec<_> = text.lines().collect();
    let Some(i) = lines.iter().rposition(|l| l.starts_with(marker)) else {
        return false;
    };
    let rule = |l: &&str| l.starts_with("────");
    if i == 0 || !rule(&lines[i - 1]) || !lines.get(i + 1).is_some_and(rule) {
        return false;
    }
    let rest = lines[i].trim_start_matches(marker).trim();
    match provider {
        Provider::Codex => {
            frame
                .cursor
                .is_some_and(|c| c.x == 2 && usize::from(c.y) == i)
                && (rest.is_empty() || rest.starts_with("Ask Codex") || rest.starts_with("Try "))
        }
        Provider::Claude => rest.is_empty() || rest.starts_with("Try \""),
    }
}

// Claude can put the version in a separate description column, sometimes
// wrapped. Resolve only from this row so aliases never inherit another version.
fn claude_name(label: &str, description: &str) -> String {
    let (name, current) = label
        .strip_suffix(" ✔")
        .map_or((label, ""), |n| (n, " (current)"));
    let family = name.split_whitespace().next().unwrap_or_default();
    if family == "Default" {
        if let Some((_, suffix)) = description.split_once("(currently ")
            && let Some((actual, _)) = suffix.split_once(')')
            && !actual.is_empty()
            && actual.len() <= 80
        {
            return format!("Default · {actual}{current}");
        }
    } else if (name == family || name[family.len()..].starts_with(" ("))
        && let Some(rest) = description
            .strip_prefix("Claude ")
            .unwrap_or(description)
            .strip_prefix(family)
        && let Some(version) = rest
            .strip_prefix(' ')
            .and_then(|s| s.split_whitespace().next())
        && version.contains('.')
        && version
            .split('.')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return format!("{family} {version}{}{current}", &name[family.len()..]);
    }
    format!("{name}{current}")
}

pub(super) fn parse(provider: Provider, text: &str) -> Option<Menu> {
    let lines: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect();
    let claude = provider == Provider::Claude;
    let start = lines.iter().rposition(|l| {
        if claude {
            l.trim() == "Select model"
        } else {
            matches!(l.trim(), "Select Model and Effort" | "Advanced Reasoning")
                || l.trim().starts_with("Select Reasoning Level for")
        }
    })?;
    let mut rows = &lines[start + 1..];
    let title = lines[start].trim();
    let models = title == "Select Model and Effort";
    let mut footer = String::new();
    for _ in 0..3 {
        let (line, rest) = rows.split_last()?;
        footer = format!("{} {footer}", line.trim());
        rows = rest;
        if footer.starts_with("enter ") || footer.starts_with("Enter ") {
            break;
        }
    }
    if !(if claude {
        footer.contains("s to use this session only")
            && footer.trim_end().ends_with("Esc to cancel")
    } else if models {
        footer.trim_end() == "enter select · esc back"
    } else {
        footer.trim_end() == "enter default · s session · esc back"
    }) {
        return None;
    }
    let mut options = Vec::new();
    let mut selected = None;
    let mut effort = None;
    for (row, &line) in rows.iter().enumerate() {
        let unnumbered = models && line.starts_with("      ") && !line[6..].starts_with(' ');
        let line = line.trim_start();
        if claude
            && let Some((level, hint)) = line.split_once(" effort")
            && hint.contains("←/→")
        {
            effort = Some(level.split_whitespace().last()?.to_owned());
            continue;
        }
        let marked = line.strip_prefix(if claude { '❯' } else { '›' });
        let active = marked.is_some();
        let raw = marked.unwrap_or(line).trim_start();
        let numbered = raw
            .split_once(". ")
            .filter(|(n, _)| n.parse::<u8>().is_ok());
        let name = if let Some((_, name)) = numbered {
            name
        } else if models && (active || unnumbered) {
            raw
        } else {
            continue;
        };
        let label = name.trim().split("  ").next()?.trim();
        if label.is_empty() || label.len() > 120 {
            return None;
        }
        if active && selected.replace(options.len()).is_some() {
            return None;
        }
        let label = if claude {
            let mut description = name.trim().strip_prefix(label)?.trim().to_owned();
            for line in rows[row + 1..]
                .iter()
                .take_while(|l| l.starts_with("        "))
            {
                description.push(' ');
                description.push_str(line.trim());
            }
            claude_name(label, description.trim_start())
        } else {
            label.to_owned()
        };
        options.push(label);
    }
    Some(Menu {
        title: if title == "Select Reasoning Level for" {
            format!("Effort for {}", rows.first()?.trim())
        } else if let Some(model) = title.strip_prefix("Select Reasoning Level for ") {
            format!("Effort for {model}")
        } else {
            title.to_owned()
        },
        options,
        selected: selected?,
        effort,
        models,
        above: rows.iter().any(|l| l.trim() == "↑"),
        below: rows.iter().any(|l| l.trim() == "↓"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Provider::{Claude, Codex};

    #[test]
    fn codex_scrolled_and_advanced_choices() {
        let m = parse(Codex, "Select Model and Effort\n↑\n 9. GPT-A  Description\n›     GPT-B (current)\n      Other 2.0  Legacy\n↓\n enter select · esc back").unwrap();
        assert_eq!(m.options, ["GPT-A", "GPT-B (current)", "Other 2.0"]);
        assert!(m.selected == 1 && m.above && m.below && m.next());
        let m = parse(Codex, "Select Reasoning Level for\n GPT-B\n 1. High\n› 2. More reasoning…\n enter default · s session · esc back").unwrap();
        assert!(m.next());
        let m = parse(Codex, "Advanced Reasoning\n ⚠ Consumes usage limits faster\n› 1. Max  Higher usage\n enter default · s session · esc back").unwrap();
        assert!(!m.next());
    }

    #[test]
    fn claude_effort_is_optional_and_model_specific() {
        let frame = "Select model\n ❯ 1. Default ✔  Use the default\n   2. Sonnet  Routine tasks\n ◐ Medium effort (default) ←/→ to adjust\n Enter to set as default · s to use\n this session only · Esc to cancel";
        let m = parse(Claude, frame).unwrap();
        assert_eq!(m.effort.as_deref(), Some("Medium"));
        assert_eq!(m.options, ["Default (current)", "Sonnet"]);
        assert!(!m.next());
        assert_eq!(
            parse(Claude, &frame.replace("←/→", "")).unwrap().effort,
            None
        );
        assert!(parse(Codex, frame).is_none());
        assert!(parse(Claude, &frame.replace("s to use", "Enter to use")).is_none());
    }

    #[test]
    fn resolve_only_the_default_rows_reported_model() {
        let frame = "Select model\n  1. Default (recommended) ✔  Use the default model\n          (currently Opus 5.5) · Pricing\n❯ 2. Sonnet  Routine tasks\n Enter to set as default · s to use this session only · Esc to cancel";
        let menu = parse(Claude, frame).unwrap();
        assert_eq!(menu.options, ["Default · Opus 5.5 (current)", "Sonnet"]);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn claude_versions_are_distinct_and_scoped_to_their_rows() {
        let frame = "Select model\n❯ 1. Opus ✔  Opus 5.5 · Fast\n  2. Opus  Opus\n          5.6 · New\n  3. Opus 5.4  Opus 5.4 · Older\n  4. Sonnet (1M context)  Claude Sonnet 5.5 · Routine\n Enter to set as default · s to use this session only · Esc to cancel";
        let menu = parse(Claude, frame).unwrap();
        assert_eq!(
            menu.options,
            [
                "Opus 5.5 (current)",
                "Opus 5.6",
                "Opus 5.4",
                "Sonnet 5.5 (1M context)"
            ]
        );
    }

    #[test]
    fn never_confirm_ambiguous_or_stale_menus() {
        let frame = "Select Model and Effort\n› 1. GPT-A\n  2. GPT-B\n enter select · esc back";
        assert!(parse(Codex, &format!("{frame}\n› pending prompt")).is_none());
        assert!(parse(Codex, &frame.replace("  2.", "› 2.")).is_none());
        assert!(parse(Codex, &frame.replace('›', " ")).is_none());
        assert!(parse(Codex, &frame.replace("enter select", "enter default")).is_none());
    }
}
