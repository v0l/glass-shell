use std::sync::Mutex;

use anyhow::{Result, bail};
use bar::quick::Password;
use bar::state::{Hub, Reading, State};
use bar::wifi::{self, Ask, Backend, Radio, Spot};
use glass_shell::pam::Secret;

#[derive(Default)]
struct Fake {
    radio: Mutex<Radio>,
    said: Mutex<Vec<String>>,
}

impl Fake {
    fn say(&self, what: impl Into<String>) {
        self.said.lock().unwrap().push(what.into());
    }

    fn change(&self, ssid: &str, change: impl Fn(&mut Spot)) {
        let mut radio = self.radio.lock().unwrap();
        radio
            .networks
            .iter_mut()
            .filter(|s| s.ssid == ssid)
            .for_each(change);
    }
}

impl Backend for Fake {
    fn read(&self) -> Result<Radio> {
        Ok(self.radio.lock().unwrap().clone())
    }

    fn scan(&self) -> Result<()> {
        self.say("scan");
        Ok(())
    }

    fn enable(&self, on: bool) -> Result<()> {
        self.radio.lock().unwrap().enabled = on;
        Ok(())
    }

    fn connect(&self, ssid: &str, password: Option<&str>) -> Result<()> {
        if password.is_some_and(|p| p != "right") {
            bail!("refused {}", password.unwrap_or_default());
        }
        self.change(ssid, |s| (s.active, s.known) = (true, true));
        Ok(())
    }

    fn disconnect(&self) -> Result<()> {
        self.radio
            .lock()
            .unwrap()
            .networks
            .iter_mut()
            .for_each(|s| s.active = false);
        Ok(())
    }

    fn forget(&self, ssid: &str) -> Result<()> {
        self.change(ssid, |s| (s.active, s.known) = (false, false));
        Ok(())
    }
}

fn fake() -> Fake {
    let spot = |ssid: &str, strength| Spot {
        ssid: ssid.into(),
        strength,
        secured: true,
        ..Spot::default()
    };
    Fake {
        radio: Mutex::new(Radio {
            device: true,
            enabled: true,
            hardware_enabled: true,
            networks: vec![spot("weak", 20), spot("", 99), spot("strong", 80)],
        }),
        ..Fake::default()
    }
}

fn radio(hub: &Hub) -> Radio {
    match hub.snapshot().wifi {
        Reading::Ready(radio) => radio,
        other => panic!("{other:?}"),
    }
}

fn join(ssid: &str, password: &str) -> Ask {
    Ask::Connect(ssid.into(), Some(Password(Secret::new(password.into()))))
}

#[test]
fn the_connected_network_comes_first_and_hidden_ones_are_left_out() {
    let (backend, hub) = (fake(), Hub::new(State::default()));
    wifi::refresh(&backend, &hub);
    let names = |hub: &Hub| -> Vec<String> {
        radio(hub).networks.into_iter().map(|s| s.ssid).collect()
    };
    assert_eq!(names(&hub), ["strong", "weak"]);
    wifi::apply(&backend, &join("weak", "right"), &hub).unwrap();
    assert_eq!(names(&hub), ["weak", "strong"]);
    wifi::apply(&backend, &Ask::Disconnect, &hub).unwrap();
    wifi::apply(&backend, &Ask::Forget("weak".into()), &hub).unwrap();
    assert!(!radio(&hub).spot("weak").unwrap().known);
    wifi::apply(&backend, &Ask::Enable(false), &hub).unwrap();
    assert!(!radio(&hub).enabled);
}

#[test]
fn a_refused_password_is_reported_without_the_password() {
    let (backend, hub) = (fake(), Hub::new(State::default()));
    let ask = join("weak", "canary");
    assert!(!format!("{ask:?}").contains("canary"));
    let why = wifi::apply(&backend, &ask, &hub).unwrap_err();
    let note = hub.snapshot().wifi_note.unwrap();
    assert!(note.contains("refused <redacted>"), "{note}");
    assert!(!format!("{why:#}{note}").contains("canary"));
    wifi::apply(&backend, &Ask::Scan, &hub).unwrap();
    assert_eq!(hub.snapshot().wifi_note, None);
}
