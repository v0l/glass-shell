mod common;

use std::sync::{Arc, Mutex};

use bar::devices::{Backend, Media};
use bar::hardware::Hardware;
use bar::session::Power;
use zbus::blocking::connection::Builder;
use zbus::interface;

type Said = Arc<Mutex<Vec<String>>>;

struct Login;

#[interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    fn can_suspend(&self) -> String {
        "na".into()
    }

    fn can_reboot(&self) -> String {
        "yes".into()
    }

    fn can_power_off(&self) -> String {
        "challenge".into()
    }
}

struct Seat(Said);

#[interface(name = "org.freedesktop.login1.Session")]
impl Seat {
    fn set_brightness(&self, subsystem: &str, name: &str, brightness: u32) {
        let said = format!("{subsystem} {name} {brightness}");
        self.0.lock().unwrap().push(said);
    }
}

struct Profiles(Said, String);

#[interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Profiles {
    #[zbus(property)]
    fn active_profile(&self) -> String {
        self.1.clone()
    }

    #[zbus(property)]
    fn set_active_profile(&mut self, name: String) {
        self.0.lock().unwrap().push(format!("profile {name}"));
        self.1 = name;
    }

    #[zbus(property)]
    fn profiles(&self) -> Vec<std::collections::HashMap<String, zbus::zvariant::OwnedValue>> {
        ["power-saver", "balanced"]
            .into_iter()
            .map(|name| {
                let text = |s: &str| zbus::zvariant::Value::from(s).try_to_owned().unwrap();
                [
                    ("Profile".to_string(), text(name)),
                    ("Driver".to_string(), text("fake")),
                ]
                .into()
            })
            .collect()
    }
}

struct Root;

#[interface(name = "org.mpris.MediaPlayer2")]
impl Root {
    #[zbus(property)]
    fn identity(&self) -> String {
        "Fake player".into()
    }
}

struct Player(Said);

#[interface(name = "org.mpris.MediaPlayer2.Player")]
impl Player {
    fn play_pause(&self) {
        self.0.lock().unwrap().push("play pause".into());
    }

    fn next(&self) {
        self.0.lock().unwrap().push("next".into());
    }

    #[zbus(property)]
    fn playback_status(&self) -> String {
        "Playing".into()
    }

    #[zbus(property)]
    fn can_control(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_pause(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_next(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn can_go_previous(&self) -> bool {
        false
    }
}

#[test]
fn the_real_backend_reads_and_drives_the_services_on_the_bus() {
    let (_bus, address) = common::private_bus();
    unsafe {
        std::env::set_var("DBUS_SYSTEM_BUS_ADDRESS", &address);
        std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address);
    }
    let said = Said::default();
    let login = "/org/freedesktop/login1";
    let _services = Builder::address(address.as_str())
        .unwrap()
        .name("org.freedesktop.login1")
        .unwrap()
        .name("org.freedesktop.UPower.PowerProfiles")
        .unwrap()
        .name("org.mpris.MediaPlayer2.fake")
        .unwrap()
        .serve_at(login, Login)
        .unwrap()
        .serve_at(format!("{login}/session/auto"), Seat(said.clone()))
        .unwrap()
        .serve_at(
            "/org/freedesktop/UPower/PowerProfiles",
            Profiles(said.clone(), "balanced".into()),
        )
        .unwrap()
        .serve_at("/org/mpris/MediaPlayer2", Root)
        .unwrap()
        .serve_at("/org/mpris/MediaPlayer2", Player(said.clone()))
        .unwrap()
        .build()
        .unwrap();

    let root = tempfile::tempdir().unwrap();
    let panel = root.path().join("class/backlight/panel");
    std::fs::create_dir_all(&panel).unwrap();
    for (file, value) in [
        ("type", "raw"),
        ("brightness", "100"),
        ("max_brightness", "400"),
    ] {
        std::fs::write(panel.join(file), value).unwrap();
    }
    let mut hardware = Hardware::new(root.path().into(), root.path().into(), String::new());

    let screens = hardware.screens(true).unwrap();
    assert_eq!(screens.found[0].percent, 25);
    hardware.set_brightness("backlight:panel", 50).unwrap();
    hardware.set_brightness("backlight:panel", 0).unwrap();

    let profiles = hardware.profiles().unwrap().unwrap();
    assert_eq!(profiles.active, "balanced");
    assert_eq!(profiles.offered, ["power-saver", "balanced"]);
    hardware.set_profile("power-saver").unwrap();
    assert_eq!(hardware.profiles().unwrap().unwrap().active, "power-saver");

    let actions = hardware.actions().unwrap();
    assert!(!actions.contains(&Power::Suspend));
    assert!(actions.contains(&Power::Reboot) && actions.contains(&Power::ShutDown));

    let players = hardware.players().unwrap();
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].name, "Fake player");
    assert!(players[0].playing && players[0].can_toggle && players[0].can_next);
    assert!(!players[0].can_previous);
    hardware.media(&players[0].id, Media::Toggle).unwrap();
    hardware.media(&players[0].id, Media::Next).unwrap();

    assert_eq!(
        *said.lock().unwrap(),
        [
            "backlight panel 200",
            "backlight panel 1",
            "profile power-saver",
            "play pause",
            "next",
        ]
    );
}
