//! Shared editor for saved endpoints. The original endpoint remains managed by
//! the system profile. Its display name can still be edited here.
use super::manager;
use crate::{
    State,
    servers::{self, Config},
    theme,
    ui::{chrome_button, controls, color, divider, form_field, label},
};
use rune::{El, TextEdit, col};

#[derive(Default)]
pub(super) struct Form {
    pub(super) style: servers::Style,
    name: TextEdit,
    host: TextEdit,
    user: TextEdit,
    port: TextEdit,
    socket: TextEdit,
    fingerprint: TextEdit,
    server_port: TextEdit,
    server_token: TextEdit,
    server_url: TextEdit,
    token_file: TextEdit,
    editing: bool,
    keep_token: bool,
    auto_server: bool,
    pub(super) embedded: bool,
    pub(super) pending: Option<(Config, crate::ssh::CheckReply)>,
    copied: bool,
    show_key: bool,
    setup_notice: Option<&'static str>,
    request: std::sync::Arc<()>,
}

impl Form {
    pub(super) fn new(cfg: Option<Config>) -> Self {
        let editing = cfg.is_some();
        let cfg = cfg.unwrap_or_else(|| Config {
            port: "22".into(),
            ..Config::default()
        });
        Self {
            embedded: !editing || !cfg.fingerprint.is_empty(),
            editing,
            auto_server: !editing,
            keep_token: !cfg.server_port.is_empty(),
            name: TextEdit::new(cfg.name),
            host: TextEdit::new(cfg.host),
            user: TextEdit::new(cfg.user),
            port: TextEdit::new(cfg.port),
            socket: TextEdit::new(cfg.socket),
            fingerprint: TextEdit::new(cfg.fingerprint),
            server_port: TextEdit::new(cfg.server_port),
            server_url: TextEdit::new(cfg.server_url),
            token_file: TextEdit::new(cfg.token_file),
            ..Self::default()
        }
    }

    pub(super) fn checking(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn automatic(&self) -> bool {
        self.auto_server
    }

    pub(super) fn values(&self, embedded: bool) -> Config {
        let read = |edit: &TextEdit| edit.text.trim().to_owned();
        let mut cfg = Config {
            name: read(&self.name),
            socket: read(&self.socket),
            ..Config::default()
        };
        if embedded {
            cfg.host = read(&self.host);
            cfg.user = read(&self.user);
            cfg.port = read(&self.port);
            cfg.fingerprint = read(&self.fingerprint);
            if self.auto_server {
                cfg.server_port = "8765".into();
                return cfg;
            }
            cfg.server_port = read(&self.server_port);
            cfg.server_token = read(&self.server_token);
        } else {
            cfg.server_url = read(&self.server_url);
            cfg.token_file = read(&self.token_file);
        }
        cfg
    }
}

fn appearance(style: servers::Style, touch: bool) -> El {
    let mut panel = col().w_full().gap(5.);
    for (icons, caption, names) in [
        (true, "Device icon", &["Desktop", "Laptop", "Server"][..]),
        (false, "Name color", &["Blue", "Violet", "Mint", "Peach"][..]),
    ] {
        let mut choices = controls::segmented_group(caption).w_full().flex_wrap();
        for (index, name) in names.iter().enumerate() {
            let value = index as u8;
            let selected = value == if icons { style.icon } else { style.tint };
            let sample = if icons {
                super::device_icon(servers::Style { icon: value, ..style })
            } else {
                rune::el().size(14., 14.).radius(7.)
                    .fill(color(servers::Style { tint: value, ..style }.ink()))
            };
            let key = format!("server-style-{name}");
            let choice = controls::segment(caption, &key, "", selected, touch, move |s, _| {
                if let Some(form) = &mut s.connection_details.form {
                    if icons { form.style.icon = value; } else { form.style.tint = value; }
                }
            }).label(format!("{caption} {name}")).help(*name)
                .grow(1.).px(0.).child(sample);
            choices = choices.child(choice);
        }
        panel = panel.child(label(caption)).child(choices);
    }
    panel
}

pub(super) fn body(s: &State, rename: bool, touch: bool, compact: bool) -> El {
    let form = s.connection_details.form.as_deref().expect("server editor");
    let embedded = s.connection_details.device.is_some() || form.embedded;
    let field = |key: &'static str,
                 caption: &str,
                 edit: &TextEdit,
                 get: fn(&mut Form) -> &mut TextEdit| {
        let base = if key == "server-fingerprint" {
            crate::ui::fingerprint_field(edit)
        } else {
            form_field(edit).h(if touch { 44. } else { 34. })
        };
        let mut input = base
            .key(key)
            .label(caption)
            .w_full()
            .border(1., color(theme::QUIET))
            .focus_ring(1., -1., color(theme::LINK))
            .on_edit(move |s: &mut State| get(s.connection_details.form.get_or_insert_default()))
            .on_input_change(|s: &mut State, _| {
                s.connection_details.error = None;
                if let Some(form) = s.connection_details.form.as_mut() {
                    form.request = Default::default();
                    form.copied = false;
                    form.setup_notice = None;
                    form.show_key = false;
                }
            });
        if key == "server-token" {
            input = input.secure();
        }
        if rename || matches!(key, "server-token" | "server-token-file") {
            input = input.on_submit(manager::save);
        }
        col()
            .key(format!("field/{key}"))
            .w_full()
            .gap(4.)
            .child(label(caption).w_full().wrap_anywhere())
            .child(input)
    };
    let mut body = col().key("server-form").w_full().gap(10.);
    let name = field("server-name", "Server name", &form.name, |f| &mut f.name);
    let name = col().w_full().gap(8.).child(name)
        .children((!rename || servers::multiple(s)).then(|| appearance(form.style, touch)));
    if rename {
        return body.child(name);
    }
    if s.connection_details.device.is_none() && !form.editing {
        let mut transport = controls::segmented_group("Connection type")
            .key("server-transport")
            .w_full()
            .flex_wrap();
        for (key, title, ssh) in [
            ("server-embedded", "Collie SSH", true),
            ("server-local", "Local socket", false),
        ] {
            transport = transport.child(
                controls::segment("server-transport", key, title, embedded == ssh, touch, move |s, _| set_embedded(s, ssh))
                    .grow(1.),
            );
        }
        body = body.child(transport);
    }
    if embedded && !form.editing {
        let paste = chrome_button("server-paste", "Paste setup code", false, paste);
        let copy = servers::public_key(s).map(|_| {
            chrome_button(
                "server-key",
                if form.copied {
                    "Key copied"
                } else {
                    "Copy SSH public key"
                },
                false,
                copy_key,
            )
        });
        body = body.child(super::setup::actions(compact, Some(paste), copy));
        if form.show_key
            && let Some(key) = servers::public_key(s)
        {
            body = body.child(
                label(key)
                    .key("server-public-key")
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            );
        }
        body = body
            .child(
                label(
                    form.setup_notice
                        .unwrap_or("Run collie-setup.py on the server or enter details below."),
                )
                .key("setup-hint")
                .w_full()
                .wrap_anywhere(),
            )
            .child(divider().key("setup-divider"));
    }
    body = body.child(name);
    if form.editing {
        let mut endpoint = vec![];
        if embedded {
            endpoint.push(format!(
                "{}@{} · port {}",
                form.user.text, form.host.text, form.port.text
            ));
            endpoint.push(form.fingerprint.text.clone());
        }
        endpoint.push(form.socket.text.clone());
        body = body
            .child(
                label(endpoint.join("\n"))
                    .w_full()
                    .wrap_anywhere()
                    .selectable(true),
            )
            .child(
                label("To change the Rex endpoint, add a new server.")
                    .w_full()
                    .wrap_anywhere(),
            );
    } else if embedded {
        let host = field("server-host", "SSH host", &form.host, |f| &mut f.host);
        let port = field("server-port", "SSH port", &form.port, |f| &mut f.port);
        body = if compact {
            body.child(host).child(port)
        } else {
            body.child(
                rune::row()
                    .key("ssh-endpoint")
                    .w_full()
                    .gap(10.)
                    .child(host.w(0.).grow(1.).min_w(0.))
                    .child(port.w(84.)),
            )
        };
        body = body
            .child(field("server-user", "SSH user", &form.user, |f| {
                &mut f.user
            }))
            .child(field(
                "server-fingerprint",
                "Host fingerprint (SHA256)",
                &form.fingerprint,
                |f| &mut f.fingerprint,
            ));
    }
    if !form.editing {
        body = body.child(field(
            "server-socket",
            "Rex socket (absolute path)",
            &form.socket,
            |f| &mut f.socket,
        ));
    }
    if embedded {
        body = body
            .child(divider())
            .child(super::setup::server_choice(form.auto_server, |s, _| {
                if let Some(f) = s.connection_details.form.as_mut() {
                    f.auto_server = !f.auto_server;
                    f.request = Default::default();
                    s.connection_details.error = None;
                }
            }));
        if form.auto_server {
            return body;
        }
    }
    let hint = if form.keep_token && embedded {
        "Keep the same port and leave the token blank to reuse it. Clear both fields for terminal access only."
    } else {
        "Leave both fields blank for terminal access only."
    };
    body = body
        .children((!embedded).then(divider))
        .child(label(hint).key("manual-hq-hint").w_full().wrap_anywhere());
    if embedded {
        body = body.child(field("server-hq-port", "Collie Server port", &form.server_port, |f| {
            &mut f.server_port
        }));
    } else {
        body = body
            .child(field("server-hq-url", "Collie Server URL", &form.server_url, |f| {
                &mut f.server_url
            }))
            .child(
                label("Example · http://127.0.0.1:8765")
                    .w_full()
                    .wrap_anywhere(),
            );
    }
    if embedded {
        body.child(field("server-token", "Collie Server token", &form.server_token, |f| {
            &mut f.server_token
        }))
    } else {
        body.child(field(
            "server-token-file",
            "Collie Server token file (local path)",
            &form.token_file,
            |f| &mut f.token_file,
        ))
    }
}

fn set_embedded(s: &mut State, embedded: bool) {
    let Some(form) = &mut s.connection_details.form else { return };
    if form.embedded == embedded || form.editing || form.checking() { return; }
    // Only the display name and style are shared between transports.
    let mut next = Form::new(None);
    next.embedded = embedded;
    next.name = TextEdit::new(form.name.text.clone());
    next.style = form.style;
    **form = next;
    s.connection_details.error = None;
}

pub(super) fn copy_key(s: &mut State, tx: &mut rune::Tx) {
    let Some(key) = servers::public_key(s) else {
        return;
    };
    let Some(form) = s.connection_details.form.as_mut() else {
        return;
    };
    s.connection_details.error = None;
    form.copied = false;
    form.show_key = true;
    form.setup_notice = Some("Copying public key…");
    form.request = Default::default();
    let request = form.request.clone();
    tx.copy_then(key, move |s: &mut State, result, tx| {
        let Some(form) = s
            .connection_details
            .form
            .as_mut()
            .filter(|f| std::sync::Arc::ptr_eq(&f.request, &request))
        else {
            return;
        };
        form.copied = result.is_ok();
        let message = if form.copied {
            "Public key copied. Add it to the SSH account’s authorized_keys."
        } else {
            "Copy failed. Select the public key above to copy it manually."
        };
        form.setup_notice = Some(message);
        tx.announce(message, rune::LiveRegion::Polite);
    });
}

pub(super) fn paste(s: &mut State, tx: &mut rune::Tx) {
    let Some(form) = s.connection_details.form.as_mut() else {
        return;
    };
    form.request = Default::default();
    let request = form.request.clone();
    tx.read_clipboard(move |s: &mut State, content, tx| {
        let Some(form) = s
            .connection_details
            .form
            .as_mut()
            .filter(|f| std::sync::Arc::ptr_eq(&f.request, &request))
        else {
            return;
        };
        match super::setup::parse(content.text()) {
            Err(e) => manager::error(s, e, tx),
            Ok(mut cfg) => {
                let token = std::mem::take(&mut cfg.server_token);
                let style = form.style;
                **form = Form::new(Some(cfg));
                form.style = style;
                form.auto_server = token.is_empty();
                form.server_token = TextEdit::new(token);
                form.editing = false;
                form.keep_token = false;
                let message = "Check the host and fingerprint before saving.";
                form.setup_notice = Some(message);
                s.connection_details.error = None;
                tx.announce(message, rune::LiveRegion::Polite);
                tx.scroll_to_instant("server-form-scroll", 0., 0.);
            }
        }
    });
}
