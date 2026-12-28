use glass_bench::Scale;
use glass_bench::check::{Screen, audit};
use glass_bench::render::TextEngine;
use glass_shell::config::Settings;
use glass_shell::theme::surface_radii;
use osd::card::{Level, level, paint, surface_size, words};
use osd::state::Card;

fn volume(percent: u32, muted: bool) -> Card {
    Card::Volume {
        device: "out".into(),
        percent,
        muted,
    }
}

fn every_card() -> Vec<Card> {
    let mut cards = vec![
        Card::Microphone {
            device: "in".into(),
            muted: false,
        },
        Card::Microphone {
            device: "in".into(),
            muted: true,
        },
    ];
    for percent in [0, 1, 44, 100, 101, 150, 1000] {
        cards.push(volume(percent, false));
        cards.push(volume(percent, true));
    }
    cards.push(Card::Brightness {
        device: "gpu".into(),
        percent: 100,
    });
    cards
}

#[test]
fn every_card_audits_clean_at_desktop_and_narrow_widths() {
    let theme = glass_shell::theme::theme("").unwrap();
    let mut meas = TextEngine::new(false);
    for width in [Settings::default().osd.width, 280] {
        for factor in [1.0, 1.25, 2.0] {
            let (w, h) = surface_size(&theme, width);
            let px = ((w as f32 * factor).round(), (h as f32 * factor).round());
            let scale = Scale {
                factor,
                width_dp: w as f32,
                height_dp: h as f32,
            };
            for card in every_card() {
                for translucent in [false, true] {
                    let p = paint(&card, &theme, factor, translucent, px.0, px.1);
                    let radii = surface_radii(&p);
                    assert!(!radii.is_empty(), "{radii:?}");
                    assert!(radii.iter().all(|r| (*r > 0.0) == translucent), "{radii:?}");
                }
                let p = paint(&card, &theme, factor, false, px.0, px.1);
                let (name, value) = words(&card);
                if level(&card).is_none() {
                    assert!(p.text_runs().contains(&name.to_string()));
                }
                assert!(p.text_runs().contains(&value));
                let screen = Screen::new(&p, scale).base(theme.ink);
                let report = audit(&mut meas, &p, &screen);
                let left = report.remaining();
                assert!(left.is_empty(), "{card:?} {width} at {factor}: {left:#?}");
            }
        }
    }
}

#[test]
fn a_level_above_full_marks_where_full_is() {
    let of = |percent| level(&volume(percent, false)).unwrap();
    assert_eq!(
        of(50),
        Level {
            fill: 0.5,
            full_mark: None,
            muted: false
        }
    );
    assert_eq!(of(100).full_mark, None);
    assert_eq!(of(125).fill, 1.0);
    assert_eq!(of(125).full_mark, Some(0.8));
    assert!(level(&volume(30, true)).unwrap().muted);
}
