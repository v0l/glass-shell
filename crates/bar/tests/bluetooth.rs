use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use bar::bluetooth::{self, Adapter, Ask, Backend, Device, Id, Radio, Reply, Talk, Wanted};
use bar::command::Runner;
use bar::panel::{Act, Line};
use bar::quick::{BluetoothPage, Input, Page, Password};
use bar::state::{Hub, Reading, State};
use glass_shell::config::BarSettings;
use glass_shell::pam::Secret;

struct Fake {
    radio: Mutex<Radio>,
    talk: Arc<Talk>,
}

impl Fake {
    fn change(&self, id: &Id, change: impl FnOnce(&mut Device)) -> Result<()> {
        let mut radio = self.radio.lock().unwrap();
        let device = radio.devices.iter_mut().find(|d| d.id() == *id);
        device.map(change).ok_or_else(|| anyhow::anyhow!("gone"))
    }
}

impl Backend for Fake {
    fn read(&self) -> Result<Radio> {
        Ok(self.radio.lock().unwrap().clone())
    }

    fn power(&self, adapter: &str, on: bool) -> Result<()> {
        let mut radio = self.radio.lock().unwrap();
        for a in radio.adapters.iter_mut().filter(|a| a.name == adapter) {
            a.powered = on;
        }
        Ok(())
    }

    fn scan(&self, _: &str, on: bool) -> Result<()> {
        self.radio.lock().unwrap().adapters[0].scanning = on;
        Ok(())
    }

    fn pair(&self, device: &Id) -> Result<()> {
        let answer = self.talk.question(&device.address, Wanted::Pin);
        match answer.blocking_recv() {
            Ok(Reply::Text(pin)) if pin.0.as_str() == "0000" => {
                self.change(device, |d| d.paired = true)
            }
            _ => bail!("authentication rejected"),
        }
    }

    fn connect(&self, device: &Id) -> Result<()> {
        self.change(device, |d| d.connected = true)
    }

    fn disconnect(&self, device: &Id) -> Result<()> {
        self.change(device, |d| d.connected = false)
    }

    fn trust(&self, device: &Id, on: bool) -> Result<()> {
        self.change(device, |d| d.trusted = on)
    }

    fn remove(&self, device: &Id) -> Result<()> {
        self.radio
            .lock()
            .unwrap()
            .devices
            .retain(|d| d.id() != *device);
        Ok(())
    }
}

fn device(address: &str, name: Option<&str>) -> Device {
    Device {
        adapter: "hci0".into(),
        address: address.into(),
        name: name.map(Into::into),
        ..Device::default()
    }
}

fn setup() -> (Arc<Hub>, Arc<Talk>, Arc<Fake>) {
    let hub = Hub::new(State::default());
    let talk = Talk::new(hub.clone());
    let radio = Radio {
        adapters: vec![Adapter {
            name: "hci0".into(),
            powered: true,
            ..Adapter::default()
        }],
        devices: vec![
            device("AA", None),
            device("BB", Some("Keyboard")),
            Device {
                paired: true,
                connected: true,
                battery: Some(70),
                ..device("CC", Some("Headphones"))
            },
        ],
    };
    let fake = Arc::new(Fake {
        radio: Mutex::new(radio),
        talk: talk.clone(),
    });
    bluetooth::refresh(&*fake, &hub);
    (hub, talk, fake)
}

fn radio(hub: &Hub) -> Radio {
    match hub.snapshot().bluetooth {
        Reading::Ready(radio) => radio,
        other => panic!("{other:?}"),
    }
}

fn id(address: &str) -> Id {
    device(address, None).id()
}

fn lines(hub: &Hub) -> Vec<Line> {
    BluetoothPage.lines(&hub.snapshot(), &BarSettings::default(), Default::default())
}

fn entries(hub: &Hub) -> Vec<(String, String, Act)> {
    let entry = |line| match line {
        Line::Entry(e) => Some((e.label, e.detail, e.act.unwrap())),
        _ => None,
    };
    lines(hub).into_iter().filter_map(entry).collect()
}

fn labels(hub: &Hub) -> Vec<String> {
    entries(hub).into_iter().map(|e| e.0).collect()
}

fn click(hub: &Hub, label: &str) {
    let found = entries(hub).into_iter().find(|e| e.0 == label);
    let Some((_, _, Act::Input(input))) = found else {
        panic!("no {label} in {:?}", labels(hub));
    };
    let runner = Runner::to(channel().0);
    BluetoothPage.input(input, hub, &runner);
}

fn until(done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(5), "timed out");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn devices_are_listed_connected_first_with_battery_and_nameless_ones_hidden() {
    let (hub, ..) = setup();
    assert_eq!(labels(&hub), ["Headphones", "Keyboard", "Scan"]);
    assert_eq!(entries(&hub)[0].1, "connected, battery 70%");
    assert_eq!(radio(&hub).devices.len(), 3);
}

#[test]
fn a_picked_device_offers_what_its_state_allows() {
    let (hub, ..) = setup();
    click(&hub, "Keyboard");
    assert_eq!(labels(&hub)[1..], ["Keyboard", "Pair", "Scan"]);
    click(&hub, "Headphones");
    assert_eq!(
        labels(&hub)[..4],
        ["Headphones", "Disconnect", "Trust", "Remove"]
    );
}

#[test]
fn the_page_pairs_with_a_pin_and_then_manages_the_device() {
    let (hub, talk, fake) = setup();
    let asks = hub.bluetooth.listen();
    let (served, handle) = (hub.clone(), fake.clone());
    let server = std::thread::spawn(move || bluetooth::serve(handle, &talk, &served, asks));
    let keyboard = || radio(&hub).device(&id("BB").key()).cloned();

    click(&hub, "Keyboard");
    click(&hub, "Pair");
    until(|| hub.snapshot().bt_prompt.is_some());
    let shown = lines(&hub);
    let asked = shown.iter().any(
        |l| matches!(l, Line::Password { key, hint } if key == "BB" && hint.contains("Keyboard")),
    );
    assert!(asked, "{shown:?}");
    let pin = Password(Secret::new("0000".into()));
    BluetoothPage.input(
        Input::Submitted("BB".into(), pin),
        &hub,
        &Runner::to(channel().0),
    );
    until(|| keyboard().is_some_and(|d| d.paired));
    assert_eq!(hub.snapshot().bt_prompt, None);

    click(&hub, "Connect");
    until(|| keyboard().is_some_and(|d| d.connected));
    click(&hub, "Disconnect");
    until(|| keyboard().is_some_and(|d| !d.connected));
    click(&hub, "Trust");
    until(|| keyboard().is_some_and(|d| d.trusted));
    click(&hub, "Stop trusting");
    until(|| keyboard().is_some_and(|d| !d.trusted));
    click(&hub, "Remove");
    until(|| keyboard().is_none());

    click(&hub, "Scan");
    until(|| radio(&hub).adapters[0].scanning);
    hub.bluetooth.send(Ask::Close);
    until(|| !radio(&hub).adapters[0].scanning);

    hub.bluetooth.send(Ask::Power("hci0".into(), false));
    until(|| !radio(&hub).powered());
    assert_eq!(labels(&hub), Vec::<String>::new());

    drop(hub.bluetooth.listen());
    server.join().unwrap();
}

#[test]
fn a_cancelled_pairing_is_reported_and_leaves_no_prompt() {
    let (hub, talk, fake) = setup();
    let (worker, paired) = (fake.clone(), hub.clone());
    let pairing =
        std::thread::spawn(move || bluetooth::apply(&*worker, &Ask::Pair(id("BB")), &paired));
    until(|| hub.snapshot().bt_prompt.is_some());
    talk.answer(Reply::No);
    assert!(pairing.join().unwrap().is_err());
    let state = hub.snapshot();
    assert_eq!(state.bt_prompt, None);
    let note = state.bt_note.unwrap();
    assert!(note.contains("authentication rejected"), "{note}");
}

#[test]
fn a_confirmation_shows_the_six_digit_code_and_a_dropped_request_clears_it() {
    let (hub, talk, _) = setup();
    let receive = talk.question("BB", Wanted::Confirm(42));
    assert!(lines(&hub).contains(&Line::Note("Does Keyboard show 000042?".into())));
    click(&hub, "Pair");
    assert_eq!(labels(&hub).last().unwrap(), "Scan");
    drop(receive);
    talk.settle();
    assert_eq!(hub.snapshot().bt_prompt, None);
}
