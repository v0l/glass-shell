use glass_shell::audio::Audio;
use serde::Serialize;

use glass_shell::backlight::Device;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Card {
    Volume {
        device: String,
        percent: u32,
        muted: bool,
    },
    Microphone {
        device: String,
        muted: bool,
    },
    Brightness {
        device: String,
        percent: u32,
    },
}

pub fn volume(audio: &Audio) -> Option<Card> {
    audio.sink().map(|d| Card::Volume {
        device: d.name.clone(),
        percent: d.percent,
        muted: d.muted,
    })
}

pub fn microphone(audio: &Audio) -> Option<Card> {
    audio
        .sources
        .iter()
        .find(|d| d.name == audio.default_source)
        .map(|d| Card::Microphone {
            device: d.name.clone(),
            muted: d.muted,
        })
}

pub fn brightness(device: &Device) -> Card {
    Card::Brightness {
        device: device.name.clone(),
        percent: device.percent(),
    }
}

impl Card {
    pub fn device(&self) -> &str {
        match self {
            Card::Volume { device, .. }
            | Card::Microphone { device, .. }
            | Card::Brightness { device, .. } => device,
        }
    }
}

#[derive(Default)]
pub struct Tracker {
    volume: Option<Card>,
    microphone: Option<Card>,
    brightness: Option<(Card, u32)>,
}

fn changed(last: &mut Option<Card>, now: Option<Card>) -> Option<Card> {
    let show = match (last.as_ref(), now.as_ref()) {
        (Some(old), Some(new)) if old.device() == new.device() && old != new => now.clone(),
        _ => None,
    };
    *last = now;
    show
}

impl Tracker {
    pub fn audio(&mut self, audio: Option<&Audio>) -> Vec<Card> {
        [
            changed(&mut self.volume, audio.and_then(volume)),
            changed(&mut self.microphone, audio.and_then(microphone)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn backlight(&mut self, device: Option<&Device>) -> Option<Card> {
        let now = device.map(|d| (brightness(d), d.brightness));
        let show = match (self.brightness.as_ref(), now.as_ref()) {
            (Some((old, was)), Some((new, is))) if old.device() == new.device() && was != is => {
                Some(new.clone())
            }
            _ => None,
        };
        self.brightness = now;
        show
    }
}

#[cfg(test)]
mod tests {
    use glass_shell::audio::Device as Sound;

    use super::*;
    use glass_shell::backlight::Kind;

    fn sound(name: &str, percent: u32, muted: bool) -> Sound {
        Sound {
            name: name.into(),
            description: name.into(),
            percent,
            muted,
        }
    }

    fn audio(sink: (&str, u32, bool), source: (&str, u32, bool)) -> Audio {
        Audio {
            sinks: vec![sound(sink.0, sink.1, sink.2)],
            sources: vec![sound(source.0, source.1, source.2)],
            default_sink: sink.0.into(),
            default_source: source.0.into(),
            ..Audio::default()
        }
    }

    #[test]
    fn only_a_change_on_the_same_device_shows_a_card() {
        let mut t = Tracker::default();
        let base = audio(("out", 40, false), ("in", 100, false));
        assert_eq!(t.audio(Some(&base)), []);
        assert_eq!(t.audio(Some(&base)), []);
        let louder = audio(("out", 45, false), ("in", 100, false));
        assert_eq!(t.audio(Some(&louder)), [volume(&louder).unwrap()]);
        let gain = audio(("out", 45, false), ("in", 60, false));
        assert_eq!(t.audio(Some(&gain)), []);
        let muted = audio(("out", 45, false), ("in", 60, true));
        assert_eq!(t.audio(Some(&muted)), [microphone(&muted).unwrap()]);
        let both = audio(("out", 45, true), ("in", 60, false));
        assert_eq!(t.audio(Some(&both)).len(), 2);
        let other = audio(("headset", 80, false), ("webcam", 60, true));
        assert_eq!(t.audio(Some(&other)), []);
    }

    #[test]
    fn a_lost_sound_server_starts_over() {
        let mut t = Tracker::default();
        t.audio(Some(&audio(("out", 40, false), ("in", 1, false))));
        assert_eq!(t.audio(None), []);
        assert_eq!(
            t.audio(Some(&audio(("out", 90, true), ("in", 1, true)))),
            []
        );
    }

    #[test]
    fn a_backlight_step_too_small_to_move_the_percent_still_shows() {
        let device = |brightness| Device {
            name: "gpu".into(),
            kind: Kind::Raw,
            brightness,
            max: 65535,
        };
        let mut t = Tracker::default();
        assert_eq!(t.backlight(Some(&device(100))), None);
        assert_eq!(t.backlight(Some(&device(100))), None);
        assert_eq!(
            t.backlight(Some(&device(101))),
            Some(brightness(&device(101)))
        );
    }
}
