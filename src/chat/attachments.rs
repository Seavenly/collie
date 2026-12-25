//! The preview and the path in the editable draft refer to the same upload.
use super::*;
use crate::ui::{chrome_button, label};
use rune::{El, col, row};

pub(super) struct Attachment {
    pub path: String,
    pub pixels: Option<rune::Pixels>,
}

pub(crate) fn attach(
    s: &mut State,
    target: &Target,
    owner: &str,
    path: String,
    thumbnail: Option<rune::Pixels>,
    tx: &mut Tx,
) -> bool {
    if !visible(s) || !agent(s).is_some_and(|a| a.id == owner && a.target == *target) {
        return false;
    }
    let draft = s.compact_drafts.entry(target.clone()).or_default();
    if draft.is_composing() {
        return false;
    }
    let sep = if draft.text.is_empty() || draft.text.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    *draft = TextEdit::new(format!("{}{sep}{path} ", draft.text));
    let c = s.chat.as_mut().unwrap();
    c.attached.push(Attachment {
        path,
        pixels: thumbnail,
    });
    if c.attached.len() > 6 {
        c.attached.remove(0);
    }
    terminal::composer::draft_changed(s, false, target);
    tx.focus_when_shown("compact-terminal-input", false);
    true
}

pub(super) fn view(s: &State, c: &Chat) -> Option<El> {
    let target = c.target.as_ref()?;
    let draft = s.compact_drafts.get(target)?;
    let mut strip = row().w_full().min_w(0.).gap(6.).px(8.).items_center();
    let count = c
        .attached
        .iter()
        .filter(|a| draft.text.contains(&a.path))
        .count();
    for (i, a) in c
        .attached
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, a)| draft.text.contains(&a.path))
        .take(1)
    {
        let path = a.path.clone();
        if let Some(p) = &a.pixels {
            strip = strip.child(
                col()
                    .size(40., 40.)
                    .pixels_fit(p, rune::SurfaceFit::Fit)
                    .label("Attached image"),
            );
        }
        {
            strip = strip
                .child(
                    label(format!("{count} attached"))
                        .min_w(0.)
                        .grow(1.)
                        .truncate(),
                )
                .child(
                    chrome_button("chat-remove-attachment", "Remove", false, move |s, tx| {
                        if !visible(s) {
                            return;
                        }
                        let c = s.chat.as_mut().unwrap();
                        if !c.attached.get(i).is_some_and(|a| a.path == path) {
                            return;
                        }
                        let t = c.target.clone().unwrap();
                        if let Some(d) = s.compact_drafts.get_mut(&t)
                            && !d.is_composing()
                            && let Some(at) = d.text.rfind(&path)
                        {
                            let mut edited = d.text.clone();
                            edited.replace_range(at..at + path.len(), "");
                            *d = TextEdit::new(edited);
                            c.attached.remove(i);
                            terminal::composer::draft_changed(s, false, &t);
                            tx.focus_when_shown("compact-terminal-input", false);
                        }
                    })
                    .h(44.),
                );
        }
    }
    (count > 0).then_some(strip)
}
