use glass_shell::config::BarSettings;
use glass_shell::pam::Secret;

use crate::command::{Command, Runner};
use crate::net::Kind;
use crate::panel::{Act, Entry, Line, interface};
use crate::state::{Hub, Reading, State};
use crate::wifi::{Ask, Radio, Spot};

#[derive(Clone, PartialEq)]
pub struct Password(pub Secret);

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Chosen(String),
    Toggled(String, bool),
    Slid(String, u32),
    Submitted(String, Password),
    Wifi(Ask),
}

pub trait Page: Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn lines(&self, state: &State, settings: &BarSettings) -> Vec<Line>;
    fn input(&self, input: Input, hub: &Hub, runner: &Runner);
}

pub const PAGES: &[&dyn Page] = &[&NetworkPage, &Sound, &Demo];

const WIFI_RADIO: &str = "wifi";

pub fn wifi_lines(state: &State) -> Vec<Line> {
    let radio = match &state.wifi {
        Reading::Waiting => return Vec::new(),
        Reading::Failed(why) => return vec![Line::Note(why.clone())],
        Reading::Ready(radio) => radio,
    };
    if !radio.device {
        return vec![Line::Note("No Wi-Fi adapter".into())];
    }
    let label = match radio.hardware_enabled {
        true => "Wi-Fi",
        false => "Wi-Fi (off by a hardware switch)",
    };
    let mut out = vec![Line::Toggle {
        key: WIFI_RADIO.into(),
        label: label.into(),
        on: radio.enabled,
    }];
    out.extend(state.wifi_note.clone().map(Line::Note));
    if radio.enabled {
        for spot in &radio.networks {
            let picked = state.wifi_pick.as_deref() == Some(spot.ssid.as_str());
            out.push(spot_line(spot));
            if picked {
                out.extend(picked_lines(spot));
            }
        }
        out.push(button("Scan again", Ask::Scan));
    }
    out
}

fn spot_line(spot: &Spot) -> Line {
    let lock = match (spot.enterprise, spot.secured) {
        (true, _) => ", enterprise",
        (false, true) => ", secured",
        (false, false) => ", open",
    };
    let saved = if spot.known { ", saved" } else { "" };
    Line::Entry(
        Entry::new(&spot.ssid, Act::Input(Input::Chosen(spot.ssid.clone())))
            .detail(format!("{}%{lock}{saved}", spot.strength))
            .marked(spot.active),
    )
}

fn button(label: &str, ask: Ask) -> Line {
    Line::Entry(Entry::new(label, Act::Input(Input::Wifi(ask))))
}

fn picked_lines(spot: &Spot) -> Vec<Line> {
    let mut out = Vec::new();
    if spot.active {
        out.push(button("Disconnect", Ask::Disconnect));
    } else if spot.known {
        out.push(button("Connect", Ask::Connect(spot.ssid.clone(), None)));
    }
    if !spot.active && spot.secured && !spot.enterprise {
        out.push(Line::Password {
            key: spot.ssid.clone(),
            hint: format!("Password for {}, then Enter", spot.ssid),
        });
    }
    if !spot.known && spot.enterprise {
        out.push(Line::Note(
            "Set this one up in the connection editor".into(),
        ));
    }
    if spot.known {
        out.push(button("Forget", Ask::Forget(spot.ssid.clone())));
    }
    out
}

fn pick(radio: Option<&Radio>, ssid: String, hub: &Hub) {
    let Some(spot) = radio.and_then(|r| r.spot(&ssid)) else {
        return;
    };
    if !spot.secured && !spot.known && !spot.active {
        hub.ask(Ask::Connect(ssid, None));
        return;
    }
    hub.update(|s| {
        s.wifi_pick = (s.wifi_pick.as_ref() != Some(&ssid)).then_some(ssid);
        s.wifi_note = None;
    });
}

pub struct NetworkPage;

impl Page for NetworkPage {
    fn name(&self) -> &'static str {
        "network"
    }

    fn title(&self) -> &'static str {
        "Network"
    }

    fn lines(&self, state: &State, _: &BarSettings) -> Vec<Line> {
        let mut out = wifi_lines(state);
        out.push(Line::Heading("Wired".into()));
        let Some(net) = state.network.ready() else {
            out.push(Line::Note("Reading interfaces".into()));
            return out;
        };
        let wired: Vec<_> = net
            .interfaces
            .iter()
            .filter(|i| i.kind == Kind::Wired)
            .collect();
        if wired.is_empty() {
            out.push(Line::Note("No wired adapter".into()));
        }
        for i in wired {
            let default = net.default.as_ref() == Some(&i.name);
            out.push(interface(i, default));
            out.extend(i.addresses.iter().skip(1).map(|a| {
                let copy = Command::Copy { text: a.clone() };
                Line::Entry(Entry::new(a, Act::Run(copy)))
            }));
        }
        out
    }

    fn input(&self, input: Input, hub: &Hub, _: &Runner) {
        match input {
            Input::Chosen(ssid) => pick(hub.snapshot().wifi.ready(), ssid, hub),
            Input::Toggled(_, on) => hub.ask(Ask::Enable(on)),
            Input::Submitted(ssid, password) => hub.ask(Ask::Connect(ssid, Some(password))),
            Input::Wifi(ask) => hub.ask(ask),
            Input::Slid(..) => {}
        }
    }
}

pub struct Sound;

impl Page for Sound {
    fn name(&self) -> &'static str {
        "sound"
    }

    fn title(&self) -> &'static str {
        "Sound"
    }

    fn lines(&self, state: &State, settings: &BarSettings) -> Vec<Line> {
        crate::panel::sound(state, settings)
    }

    fn input(&self, _: Input, _: &Hub, _: &Runner) {}
}

pub fn lines(pages: &[&dyn Page], at: usize, state: &State, settings: &BarSettings) -> Vec<Line> {
    let at = at.min(pages.len().saturating_sub(1));
    let Some(page) = pages.get(at) else {
        return vec![Line::Note("No pages".into())];
    };
    let tabs = Line::Segments {
        options: pages
            .iter()
            .enumerate()
            .map(|(i, p)| (p.title().to_string(), Act::Page(i)))
            .collect(),
        selected: Some(at),
    };
    std::iter::once(tabs)
        .chain(page.lines(state, settings))
        .collect()
}

const DEMO_CHOICES: [&str; 3] = ["Studio", "Kitchen", "Garage"];
const DEMO_RADIO: &str = "radio";
const DEMO_LEVEL: &str = "level";
const DEMO_SECRET: &str = "password";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DemoState {
    pub off: bool,
    pub level: Option<u32>,
    pub chosen: usize,
    pub unlocked: bool,
}

pub struct Demo;

impl Page for Demo {
    fn name(&self) -> &'static str {
        "demo"
    }

    fn title(&self) -> &'static str {
        "Demo"
    }

    fn lines(&self, state: &State, _: &BarSettings) -> Vec<Line> {
        let demo = &state.demo;
        let mut out = vec![
            Line::Toggle {
                key: DEMO_RADIO.into(),
                label: "Example radio".into(),
                on: !demo.off,
            },
            Line::Slider {
                key: DEMO_LEVEL.into(),
                label: "Level".into(),
                value: demo.level.unwrap_or(40),
                max: 100,
            },
            Line::Rule,
            Line::Heading("Devices".into()),
        ];
        out.extend(DEMO_CHOICES.iter().enumerate().map(|(i, name)| {
            Line::Entry(Entry {
                label: (*name).into(),
                detail: if i == demo.chosen { "in use" } else { "" }.into(),
                marked: i == demo.chosen,
                enabled: !demo.off,
                submenu: false,
                act: Some(Act::Input(Input::Chosen((*name).into()))),
            })
        }));
        out.push(Line::Password {
            key: DEMO_SECRET.into(),
            hint: "Password, then Enter".into(),
        });
        if demo.unlocked {
            out.push(Line::Note("Password received".into()));
        }
        out
    }

    fn input(&self, input: Input, hub: &Hub, _: &Runner) {
        hub.update(|s| match input {
            Input::Chosen(name) => {
                if let Some(at) = DEMO_CHOICES.iter().position(|c| *c == name) {
                    s.demo.chosen = at;
                }
            }
            Input::Toggled(_, on) => s.demo.off = !on,
            Input::Slid(_, value) => s.demo.level = Some(value),
            Input::Submitted(_, password) => s.demo.unlocked = !password.0.is_empty(),
            Input::Wifi(_) => {}
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Named(&'static str);

    impl Page for Named {
        fn name(&self) -> &'static str {
            self.0
        }

        fn title(&self) -> &'static str {
            self.0
        }

        fn lines(&self, _: &State, _: &BarSettings) -> Vec<Line> {
            vec![Line::Note(self.0.into())]
        }

        fn input(&self, _: Input, _: &Hub, _: &Runner) {}
    }

    #[test]
    fn tabs_pick_the_page_shown() {
        let pages: &[&dyn Page] = &[&Named("a"), &Named("b")];
        for (at, shown) in [(0, "a"), (1, "b"), (9, "b")] {
            let lines = lines(pages, at, &State::default(), &BarSettings::default());
            assert_eq!(lines[1], Line::Note(shown.into()));
        }
    }

    #[test]
    fn a_password_never_shows_in_debug_output() {
        let act = Act::Input(Input::Submitted(
            "k".into(),
            Password(Secret::new("canary".into())),
        ));
        assert!(!format!("{act:?}").contains("canary"));
    }
}
