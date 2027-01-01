use glass_shell::config::BarSettings;
use glass_shell::pam::Secret;

use crate::bluetooth::{self, Device, Reply, Wanted};

use crate::command::{Command, Runner};
use crate::devices::{self, Media, Player, Via};
use crate::net::Kind;
use crate::panel::{Act, Entry, Line, View, battery, interface, power};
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
    Bluetooth(bluetooth::Ask),
    Device(devices::Ask),
}

pub trait Page: Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn lines(&self, state: &State, settings: &BarSettings, view: View) -> Vec<Line>;
    fn input(&self, input: Input, hub: &Hub, runner: &Runner);
}

pub const PAGES: &[&dyn Page] = &[
    &NetworkPage,
    &BluetoothPage,
    &Sound,
    &PowerPage,
    &MediaPage,
    &Demo,
];

fn act(label: &str, ask: bluetooth::Ask) -> Line {
    Line::Entry(Entry::new(label, Act::Input(Input::Bluetooth(ask))))
}

fn prompt_lines(prompt: &bluetooth::Prompt) -> Vec<Line> {
    let name = &prompt.name;
    let yes = || act("Pair", bluetooth::Ask::Reply(Reply::Yes));
    let code = |what: &str| Line::Password {
        key: prompt.address.clone(),
        hint: format!("{what} for {name}, then Enter"),
    };
    let mut out = match &prompt.wanted {
        Wanted::Pin => vec![code("PIN")],
        Wanted::Passkey => vec![code("Passkey")],
        Wanted::Confirm(passkey) => {
            vec![Line::Note(format!("Does {name} show {passkey:06}?")), yes()]
        }
        Wanted::Authorize => vec![Line::Note(format!("Pair with {name}?")), yes()],
        Wanted::Show(code) => vec![Line::Note(format!("Type {code} on {name}, then Enter"))],
    };
    if !matches!(prompt.wanted, Wanted::Show(_)) {
        out.push(act("Cancel", bluetooth::Ask::Reply(Reply::No)));
    }
    out
}

fn device_line(device: &Device) -> Line {
    let mut detail = vec![match (device.connected, device.paired) {
        (true, _) => "connected".to_string(),
        (false, true) => "paired".to_string(),
        (false, false) => "new".to_string(),
    }];
    detail.extend(device.battery.map(|b| format!("battery {b}%")));
    let key = device.id().key();
    Line::Entry(
        Entry::new(device.label(), Act::Input(Input::Chosen(key)))
            .detail(detail.join(", "))
            .marked(device.connected),
    )
}

fn device_actions(device: &Device) -> Vec<Line> {
    use bluetooth::Ask;
    let id = device.id();
    let mut out = vec![match (device.connected, device.paired) {
        (true, _) => act("Disconnect", Ask::Disconnect(id.clone())),
        (false, true) => act("Connect", Ask::Connect(id.clone())),
        (false, false) => act("Pair", Ask::Pair(id.clone())),
    }];
    if device.paired {
        let label = if device.trusted {
            "Stop trusting"
        } else {
            "Trust"
        };
        out.push(act(label, Ask::Trust(id.clone(), !device.trusted)));
        out.push(act("Remove", Ask::Remove(id)));
    }
    out
}

pub struct BluetoothPage;

impl Page for BluetoothPage {
    fn name(&self) -> &'static str {
        "bluetooth"
    }

    fn title(&self) -> &'static str {
        "Bluetooth"
    }

    fn lines(&self, state: &State, _: &BarSettings, _: View) -> Vec<Line> {
        let radio = match &state.bluetooth {
            Reading::Waiting => return vec![Line::Note("Reading Bluetooth".into())],
            Reading::Failed(why) => return vec![Line::Note(why.clone())],
            Reading::Ready(radio) => radio,
        };
        if radio.adapters.is_empty() {
            return vec![Line::Note("No Bluetooth adapter".into())];
        }
        let mut out = Vec::new();
        out.extend(state.bt_note.clone().map(Line::Note));
        if let Some(prompt) = &state.bt_prompt {
            out.extend(prompt_lines(prompt));
            out.push(Line::Rule);
        }
        let several = radio.adapters.len() > 1;
        for adapter in &radio.adapters {
            out.push(Line::Toggle {
                key: adapter.name.clone(),
                label: match several {
                    true => format!("Bluetooth {}", adapter.alias),
                    false => "Bluetooth".into(),
                },
                on: adapter.powered,
            });
            if !adapter.powered {
                continue;
            }
            for device in radio.devices.iter().filter(|d| {
                d.adapter == adapter.name && (d.paired || d.connected || d.name.is_some())
            }) {
                out.push(device_line(device));
                if state.bt_pick == Some(device.id().key()) {
                    out.extend(device_actions(device));
                }
            }
            let label = match adapter.scanning {
                true => "Stop scanning",
                false => "Scan",
            };
            let scan = bluetooth::Ask::Scan(adapter.name.clone(), !adapter.scanning);
            out.push(act(label, scan));
        }
        out
    }

    fn input(&self, input: Input, hub: &Hub, _: &Runner) {
        match input {
            Input::Chosen(key) => {
                hub.update(|s| {
                    s.bt_pick = (s.bt_pick.as_ref() != Some(&key)).then_some(key);
                    s.bt_note = None;
                });
            }
            Input::Toggled(adapter, on) => {
                hub.bluetooth.send(bluetooth::Ask::Power(adapter, on));
            }
            Input::Submitted(_, text) => {
                let reply = bluetooth::Ask::Reply(Reply::Text(text));
                hub.bluetooth.send(reply);
            }
            Input::Bluetooth(ask) => hub.bluetooth.send(ask),
            Input::Wifi(_) | Input::Slid(..) | Input::Device(_) => {}
        }
    }
}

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
        hub.wifi.send(Ask::Connect(ssid, None));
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

    fn lines(&self, state: &State, _: &BarSettings, _: View) -> Vec<Line> {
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
            Input::Toggled(_, on) => hub.wifi.send(Ask::Enable(on)),
            Input::Submitted(ssid, password) => {
                hub.wifi.send(Ask::Connect(ssid, Some(password)));
            }
            Input::Wifi(ask) => hub.wifi.send(ask),
            Input::Slid(..) | Input::Bluetooth(_) | Input::Device(_) => {}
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

    fn lines(&self, state: &State, settings: &BarSettings, _: View) -> Vec<Line> {
        crate::panel::sound(state, settings)
    }

    fn input(&self, _: Input, _: &Hub, _: &Runner) {}
}

fn screen_lines(state: &State) -> Vec<Line> {
    let screens = match &state.devices.screens {
        Reading::Waiting => return vec![Line::Note("Looking for screens".into())],
        Reading::Failed(why) => return vec![Line::Note(why.clone())],
        Reading::Ready(screens) => screens,
    };
    let mut out: Vec<Line> = screens
        .found
        .iter()
        .map(|s| Line::Slider {
            key: s.id.clone(),
            label: match s.via {
                Via::Backlight => s.name.clone(),
                Via::Ddc => format!("Monitor {}", s.name),
            },
            value: s.percent,
            max: 100,
        })
        .collect();
    if out.is_empty() {
        out.push(Line::Note("No screen brightness to set".into()));
    }
    out
}

fn profile_lines(state: &State) -> Vec<Line> {
    match &state.devices.profiles {
        Reading::Ready(Some(profiles)) => {
            let pick = |name: &String| {
                let ask = devices::Ask::Profile(name.clone());
                (profile_label(name), Act::Input(Input::Device(ask)))
            };
            vec![
                Line::Heading("Power profile".into()),
                Line::Segments {
                    options: profiles.offered.iter().map(pick).collect(),
                    selected: profiles.offered.iter().position(|p| *p == profiles.active),
                },
            ]
        }
        Reading::Failed(why) => vec![Line::Note(why.clone())],
        Reading::Ready(None) | Reading::Waiting => Vec::new(),
    }
}

fn profile_label(name: &str) -> String {
    match name {
        "power-saver" => "Saver".into(),
        "balanced" => "Balanced".into(),
        "performance" => "Performance".into(),
        other => other.into(),
    }
}

pub struct PowerPage;

impl Page for PowerPage {
    fn name(&self) -> &'static str {
        "power"
    }

    fn title(&self) -> &'static str {
        "Power"
    }

    fn lines(&self, state: &State, _: &BarSettings, view: View) -> Vec<Line> {
        let mut out = screen_lines(state);
        out.extend(profile_lines(state));
        if matches!(state.battery, Reading::Ready(Some(_))) {
            out.extend(battery(state));
        }
        out.push(Line::Rule);
        out.extend(power(state, view.asked));
        out
    }

    fn input(&self, input: Input, hub: &Hub, _: &Runner) {
        match input {
            Input::Slid(id, percent) => {
                hub.update(|s| {
                    if let Reading::Ready(screens) = &mut s.devices.screens {
                        screens
                            .found
                            .iter_mut()
                            .filter(|screen| screen.id == id)
                            .for_each(|screen| screen.percent = percent);
                    }
                });
                hub.devices.send(devices::Ask::Brightness(id, percent));
            }
            Input::Device(ask) => hub.devices.send(ask),
            _ => {}
        }
    }
}

fn player_lines(player: &Player) -> Vec<Line> {
    let mut out = vec![Line::Heading(player.name.clone())];
    let track: Vec<&str> = [&player.title, &player.artist]
        .into_iter()
        .filter(|t| !t.is_empty())
        .map(String::as_str)
        .collect();
    out.extend(track.into_iter().map(|t| Line::Note(t.into())));
    let toggle = if player.playing { "Pause" } else { "Play" };
    let buttons = [
        (player.can_previous, "Previous", Media::Previous),
        (player.can_toggle, toggle, Media::Toggle),
        (player.can_next, "Next", Media::Next),
    ];
    let options: Vec<_> = buttons
        .into_iter()
        .filter(|(can, ..)| *can)
        .map(|(_, label, what)| {
            let ask = devices::Ask::Media(player.id.clone(), what);
            (label.to_string(), Act::Input(Input::Device(ask)))
        })
        .collect();
    if !options.is_empty() {
        out.push(Line::Segments {
            options,
            selected: None,
        });
    }
    out
}

pub struct MediaPage;

impl Page for MediaPage {
    fn name(&self) -> &'static str {
        "media"
    }

    fn title(&self) -> &'static str {
        "Media"
    }

    fn lines(&self, state: &State, _: &BarSettings, _: View) -> Vec<Line> {
        match &state.devices.players {
            Reading::Waiting => vec![Line::Note("Looking for players".into())],
            Reading::Failed(why) => vec![Line::Note(why.clone())],
            Reading::Ready(players) if players.is_empty() => {
                vec![Line::Note("Nothing is playing".into())]
            }
            Reading::Ready(players) => players.iter().flat_map(player_lines).collect(),
        }
    }

    fn input(&self, input: Input, hub: &Hub, _: &Runner) {
        if let Input::Device(ask) = input {
            hub.devices.send(ask);
        }
    }
}

pub fn lines(pages: &[&dyn Page], view: View, state: &State, settings: &BarSettings) -> Vec<Line> {
    let at = view.page.min(pages.len().saturating_sub(1));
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
        .chain(page.lines(state, settings, view))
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

    fn lines(&self, state: &State, _: &BarSettings, _: View) -> Vec<Line> {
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
            Input::Wifi(_) | Input::Bluetooth(_) | Input::Device(_) => {}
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

        fn lines(&self, _: &State, _: &BarSettings, _: View) -> Vec<Line> {
            vec![Line::Note(self.0.into())]
        }

        fn input(&self, _: Input, _: &Hub, _: &Runner) {}
    }

    #[test]
    fn tabs_pick_the_page_shown() {
        let pages: &[&dyn Page] = &[&Named("a"), &Named("b")];
        for (at, shown) in [(0, "a"), (1, "b"), (9, "b")] {
            let view = View {
                page: at,
                ..View::default()
            };
            let lines = lines(pages, view, &State::default(), &BarSettings::default());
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
