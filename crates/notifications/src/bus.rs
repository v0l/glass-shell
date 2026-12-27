use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;

use anyhow::{Context, Result, anyhow};
use quick_xml::events::Event as Xml;
use zbus::blocking::{Connection, connection};
use zbus::fdo;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;

use crate::center::{Action, Expiry, Note, Reason, Signal, Urgency};
use crate::hub::Hub;

pub const NAME: &str = "org.freedesktop.Notifications";
pub const PATH: &str = "/org/freedesktop/Notifications";
pub const CONTROL: &str = "io.github.v0l.GlassShell.Notifications";
const SPEC: &str = "1.2";

pub fn plain(body: &str) -> String {
    parse_markup(body).unwrap_or_else(|| body.to_string())
}

fn parse_markup(body: &str) -> Option<String> {
    let mut reader = quick_xml::Reader::from_str(body);
    let mut out = String::new();
    let mut open = 0usize;
    loop {
        match reader.read_event().ok()? {
            Xml::Text(t) => out.push_str(&t.decode().ok()?),
            Xml::GeneralRef(r) => match r.resolve_char_ref().ok()? {
                Some(c) => out.push(c),
                None => out.push_str(quick_xml::escape::resolve_xml_entity(&r.decode().ok()?)?),
            },
            Xml::Start(tag) => {
                known(tag.name().as_ref())?;
                open += 1;
            }
            Xml::End(_) => open = open.checked_sub(1)?,
            Xml::Empty(tag) => {
                known(tag.name().as_ref())?;
                if tag.name().as_ref() == b"br" {
                    out.push('\n');
                }
            }
            Xml::Eof => return (open == 0).then_some(out),
            _ => return None,
        }
    }
}

fn known(tag: &[u8]) -> Option<()> {
    matches!(tag, b"b" | b"i" | b"u" | b"a" | b"img" | b"br").then_some(())
}

fn hint<T: TryFrom<OwnedValue>>(hints: &mut HashMap<String, OwnedValue>, key: &str) -> Option<T> {
    hints.remove(key).and_then(|v| T::try_from(v).ok())
}

pub fn note(
    app: &str,
    summary: &str,
    body: &str,
    actions: Vec<String>,
    mut hints: HashMap<String, OwnedValue>,
) -> Note {
    let mut pairs = actions.into_iter();
    let actions = std::iter::from_fn(|| {
        Some(Action {
            key: pairs.next()?,
            label: pairs.next()?,
        })
    })
    .collect();
    let urgency = match hint::<u8>(&mut hints, "urgency") {
        Some(0) => Urgency::Low,
        Some(2) => Urgency::Critical,
        _ => Urgency::Normal,
    };
    Note {
        app: app.into(),
        summary: summary.into(),
        body: plain(body),
        actions,
        urgency,
        resident: hint(&mut hints, "resident").unwrap_or(false),
        transient: hint(&mut hints, "transient").unwrap_or(false),
    }
}

struct Server {
    hub: Arc<Hub>,
}

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Server {
    fn get_capabilities(&self) -> Vec<&'static str> {
        vec!["actions", "body"]
    }

    fn get_server_information(&self) -> (&'static str, &'static str, &'static str, &'static str) {
        ("glass-shell", "v0l", env!("CARGO_PKG_VERSION"), SPEC)
    }

    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        _app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<String>,
        hints: HashMap<String, OwnedValue>,
        expire_timeout: i32,
    ) -> u32 {
        let note = note(app_name, summary, body, actions, hints);
        let shape = format!(
            "{:?}, summary {} chars, body {} chars, {} actions, expires {:?}",
            note.urgency,
            note.summary.chars().count(),
            note.body.chars().count(),
            note.actions.len(),
            Expiry::from_millis(expire_timeout),
        );
        let id = self
            .hub
            .notify(note, replaces_id, Expiry::from_millis(expire_timeout));
        log::info!("notification {id}: {shape}");
        id
    }

    fn close_notification(&self, id: u32) {
        self.hub.close(id, Reason::Closed);
    }

    #[zbus(signal)]
    async fn notification_closed(
        emitter: &SignalEmitter<'_>,
        id: u32,
        reason: u32,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn action_invoked(
        emitter: &SignalEmitter<'_>,
        id: u32,
        action_key: &str,
    ) -> zbus::Result<()>;
}

struct Control {
    hub: Arc<Hub>,
}

fn json(value: &impl serde::Serialize) -> fdo::Result<String> {
    serde_json::to_string(value).map_err(|e| fdo::Error::Failed(e.to_string()))
}

#[zbus::interface(name = "io.github.v0l.GlassShell.Notifications")]
impl Control {
    fn list(&self) -> fdo::Result<String> {
        json(&self.hub.live())
    }

    fn history(&self) -> fdo::Result<String> {
        json(&self.hub.history())
    }

    fn status(&self) -> fdo::Result<String> {
        json(&self.hub.status())
    }

    fn dismiss(&self, id: u32) -> bool {
        self.hub.close(id, Reason::Dismissed)
    }

    fn dismiss_all(&self) -> u32 {
        u32::try_from(self.hub.close_all()).unwrap_or(u32::MAX)
    }

    fn invoke(&self, id: u32, action: &str) -> bool {
        self.hub.invoke(id, action)
    }

    fn set_paused(&self, paused: bool) {
        self.hub.set_paused(paused);
    }

    fn forget(&self, id: u32) -> bool {
        self.hub.forget(id)
    }

    fn clear_history(&self) {
        self.hub.clear_history();
    }
}

pub fn serve(hub: Arc<Hub>) -> Result<Connection> {
    let built = connection::Builder::session()
        .context("find the session bus")?
        .replace_existing_names(false)
        .serve_at(PATH, Server { hub: hub.clone() })?
        .serve_at(PATH, Control { hub })?
        .name(NAME)?
        .build();
    match built {
        Ok(connection) => Ok(connection),
        Err(zbus::Error::NameTaken) => Err(anyhow!(
            "another notification daemon owns {NAME}, stop it first (dunst, mako)"
        )),
        Err(e) => Err(e).context("connect to the session bus"),
    }
}

pub fn emit(connection: &Connection, signals: Receiver<Signal>) -> Result<()> {
    let server = connection
        .object_server()
        .interface::<_, Server>(PATH)
        .context("find the served interface")?;
    for signal in signals {
        let emitter = server.signal_emitter();
        let sent = zbus::block_on(async {
            match &signal {
                Signal::Closed { id, reason } => {
                    Server::notification_closed(emitter, *id, *reason as u32).await
                }
                Signal::Invoked { id, action } => {
                    Server::action_invoked(emitter, *id, action).await
                }
            }
        });
        if let Err(e) = sent {
            log::error!("send a signal: {e}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_reduced_to_its_text_and_anything_else_is_left_alone() {
        for (body, text) in [
            ("plain", "plain"),
            ("<b>bold</b> and <i>slanted</i>", "bold and slanted"),
            (
                "<a href=\"https://x.example\">link</a> &amp; &#65;",
                "link & A",
            ),
            ("one<br/>two", "one\ntwo"),
            ("a < b", "a < b"),
            ("fish & chips", "fish & chips"),
            ("<script>x</script>", "<script>x</script>"),
            ("<b>unclosed", "<b>unclosed"),
            ("Vec<u8>", "Vec<u8>"),
        ] {
            assert_eq!(plain(body), text, "{body}");
        }
    }

    #[test]
    fn hints_and_action_pairs_are_read_and_an_odd_action_is_dropped() {
        let hints = HashMap::from([
            ("urgency".to_string(), OwnedValue::from(2u8)),
            ("resident".to_string(), OwnedValue::from(true)),
        ]);
        let actions = ["default", "Open", "odd"].map(String::from).to_vec();
        let n = note("app", "s", "b", actions, hints);
        assert_eq!(n.urgency, Urgency::Critical);
        assert!(n.resident && !n.transient);
        assert_eq!(n.actions.len(), 1);
    }
}
