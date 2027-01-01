use glass_shell::config::BarSettings;
use glass_shell::pam::Secret;

use crate::command::Runner;
use crate::panel::{Act, Entry, Line};
use crate::state::{Hub, State};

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
}

pub trait Page: Sync {
    fn name(&self) -> &'static str;
    fn title(&self) -> &'static str;
    fn lines(&self, state: &State, settings: &BarSettings) -> Vec<Line>;
    fn input(&self, input: Input, hub: &Hub, runner: &Runner);
}

pub const PAGES: &[&dyn Page] = &[&Sound, &Demo];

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
