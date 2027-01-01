use anyhow::{Result, bail};
use bar::command::{Command, Runner};
use bar::devices::{self, Ask, Backend, Media, Player, Profiles, Screen, Screens, Via};
use bar::panel::{Act, Line, View};
use bar::power::{Battery, Flow};
use bar::quick::{self, Input, Page};
use bar::session::Power;
use bar::state::{Hub, Reading, State};
use glass_shell::config::BarSettings;

#[derive(Default)]
struct Fake {
    screens: Vec<Screen>,
    profiles: Option<Profiles>,
    players: Vec<Player>,
    actions: Vec<Power>,
    broken: bool,
    said: Vec<String>,
}

impl Fake {
    fn answer<T>(&self, value: T) -> Result<T> {
        if self.broken {
            bail!("no bus");
        }
        Ok(value)
    }
}

impl Backend for Fake {
    fn screens(&mut self, _: bool) -> Result<Screens> {
        self.answer(Screens {
            found: self.screens.clone(),
            skipped: Vec::new(),
        })
    }

    fn set_brightness(&mut self, id: &str, percent: u32) -> Result<()> {
        self.said.push(format!("brightness {id} {percent}"));
        self.answer(())
    }

    fn profiles(&mut self) -> Result<Option<Profiles>> {
        self.answer(self.profiles.clone())
    }

    fn set_profile(&mut self, name: &str) -> Result<()> {
        self.said.push(format!("profile {name}"));
        self.answer(())
    }

    fn players(&mut self) -> Result<Vec<Player>> {
        self.answer(self.players.clone())
    }

    fn media(&mut self, id: &str, what: Media) -> Result<()> {
        self.said.push(format!("media {id} {what:?}"));
        self.answer(())
    }

    fn actions(&mut self) -> Result<Vec<Power>> {
        self.answer(self.actions.clone())
    }
}

fn screen(id: &str, via: Via) -> Screen {
    Screen {
        id: id.into(),
        name: id.into(),
        percent: 40,
        via,
    }
}

fn full() -> Fake {
    Fake {
        screens: vec![
            screen("backlight:panel", Via::Backlight),
            screen("ddc:3", Via::Ddc),
        ],
        profiles: Some(Profiles {
            active: "balanced".into(),
            offered: vec!["power-saver".into(), "balanced".into()],
        }),
        players: vec![Player {
            id: "org.mpris.MediaPlayer2.a".into(),
            name: "A".into(),
            title: "Song".into(),
            playing: true,
            can_previous: false,
            can_toggle: true,
            can_next: true,
            ..Player::default()
        }],
        actions: Power::ALL.to_vec(),
        ..Fake::default()
    }
}

fn page(name: &str) -> &'static dyn Page {
    *quick::PAGES.iter().find(|p| p.name() == name).unwrap()
}

fn lines(name: &str, state: &State, asked: Option<Power>) -> Vec<Line> {
    let view = View {
        asked,
        ..View::default()
    };
    page(name).lines(state, &BarSettings::default(), view)
}

fn acts(lines: &[Line]) -> Vec<Act> {
    lines
        .iter()
        .flat_map(|l| match l {
            Line::Segments { options, .. } => options.iter().map(|o| o.1.clone()).collect(),
            Line::Entry(e) => e.act.clone().into_iter().collect(),
            _ => Vec::new(),
        })
        .collect()
}

fn sliders(lines: &[Line]) -> usize {
    lines
        .iter()
        .filter(|l| matches!(l, Line::Slider { .. }))
        .count()
}

#[test]
fn a_page_offers_only_what_the_machine_has() {
    for present in 0..32u32 {
        let has = |bit: u32| present & (1 << bit) != 0;
        let mut fake = full();
        if !has(0) {
            fake.screens.clear();
        }
        if !has(1) {
            fake.profiles = None;
        }
        if !has(2) {
            fake.players.clear();
        }
        if !has(3) {
            fake.actions = vec![Power::Lock];
        }
        let state = State {
            devices: devices::read(&mut fake, true),
            battery: Reading::Ready(has(4).then_some(Battery {
                percent: 50,
                flow: Flow::Discharging,
                seconds_left: None,
            })),
            ..State::default()
        };
        let power = lines("power", &state, None);
        assert_eq!(sliders(&power), if has(0) { 2 } else { 0 });
        assert_eq!(
            power.contains(&Line::Heading("Power profile".into())),
            has(1)
        );
        assert_eq!(power.contains(&Line::Heading("Battery 50%".into())), has(4));
        let asks: Vec<_> = acts(&power)
            .into_iter()
            .filter(|a| matches!(a, Act::Ask(Some(_))))
            .collect();
        assert_eq!(asks.len(), if has(3) { 5 } else { 1 });
        assert_eq!(!acts(&lines("media", &state, None)).is_empty(), has(2));
    }
}

#[test]
fn a_broken_backend_says_why_and_offers_no_controls() {
    let mut fake = Fake {
        broken: true,
        ..full()
    };
    let state = State {
        devices: devices::read(&mut fake, true),
        ..State::default()
    };
    assert!(state.devices.failed());
    let media = lines("media", &state, None);
    assert_eq!(media, [Line::Note("no bus".into())]);
    assert_eq!(sliders(&lines("power", &state, None)), 0);
}

#[test]
fn a_power_action_runs_only_after_the_confirm() {
    let state = State {
        devices: devices::read(&mut full(), true),
        ..State::default()
    };
    let finishes = |lines: &[Line]| {
        acts(lines)
            .into_iter()
            .filter(|a| matches!(a, Act::Finish(Command::Power { .. })))
            .count()
    };
    assert_eq!(finishes(&lines("power", &state, None)), 0);
    for action in Power::ALL {
        let asked = lines("power", &state, Some(action));
        assert_eq!(finishes(&asked), 1);
        assert!(acts(&asked).contains(&Act::Ask(None)));
    }
}

#[test]
fn what_is_pressed_reaches_the_backend() {
    let mut fake = full();
    let hub = Hub::new(State::default());
    let asks = hub.devices.listen();
    devices::refresh(&mut fake, &hub, true);
    let runner = Runner::to(std::sync::mpsc::channel().0);

    page("power").input(Input::Slid("ddc:3".into(), 70), &hub, &runner);
    let shown = hub.snapshot().devices.screens.ready().unwrap().clone();
    assert_eq!(shown.found[1].percent, 70);

    let state = hub.snapshot();
    let pressed = acts(&lines("power", &state, None))
        .into_iter()
        .chain(acts(&lines("media", &state, None)));
    for act in pressed {
        if let Act::Input(input) = act {
            page("media").input(input, &hub, &runner);
        }
    }
    devices::apply(&mut fake, asks.try_iter().collect::<Vec<Ask>>());
    assert_eq!(
        fake.said,
        [
            "brightness ddc:3 70",
            "profile power-saver",
            "profile balanced",
            "media org.mpris.MediaPlayer2.a Toggle",
            "media org.mpris.MediaPlayer2.a Next",
        ]
    );
}
