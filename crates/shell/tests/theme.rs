use glass_bench::render::Item;
use glass_bench::{Color, Painter, Rect};
use glass_shell::theme::{Panel, lens, named, outlines, theme, well};

const RING: f32 = 2.0;

#[test]
fn the_pane_sheen_fades_downward() {
    let t = theme("").unwrap();
    let mut p = Painter::new(200.0, 200.0);
    lens(
        &mut p,
        &t,
        1.0,
        Rect::new(0.0, 0.0, 100.0, 100.0),
        8.0,
        t.paper,
        None,
    );
    let Some(Item::Quad(sheen, _)) = p.items.last() else {
        panic!("no sheen");
    };
    assert!(
        sheen.grad[0].abs() < 1e-5 && sheen.grad[1] > 0.99,
        "{:?}",
        sheen.grad
    );
}

struct Drawn {
    rect: [f32; 4],
    uv: [f32; 4],
    c0: [f32; 4],
    misc: [f32; 4],
    inset: bool,
}

fn quads(p: &Painter) -> Vec<Drawn> {
    p.items
        .iter()
        .filter_map(|item| match item {
            Item::Quad(q, _) => Some(Drawn {
                rect: q.rect,
                uv: q.uv,
                c0: q.c0,
                misc: q.misc,
                inset: q.is_inset_shadow(),
            }),
            _ => None,
        })
        .collect()
}

#[test]
fn no_shared_surface_draws_an_outline() {
    let t = theme("").unwrap();
    let rect = Rect::new(10.0, 10.0, 200.0, 100.0);
    for translucent in [true, false] {
        let mut p = Painter::new(300.0, 200.0);
        lens(&mut p, &t, 1.25, rect, 18.0, named(&t, "tint"), None);
        Panel::fill(&mut p, &t, 1.25, translucent, rect);
        well(&mut p, &t, 1.25, rect, 12.0);
        assert!(quads(&p).iter().all(|q| q.misc[2] != RING));
    }
}

#[test]
fn only_focus_and_state_rings_are_not_outlines() {
    let t = theme("").unwrap();
    let rect = Rect::new(10.0, 10.0, 200.0, 100.0);
    let mut p = Painter::new(300.0, 200.0);
    p.fill(rect, 8.0, t.ink);
    for colour in [t.accent, t.paper, named(&t, "critical")] {
        p.ring(rect, 8.0, 2.0, colour);
    }
    assert!(outlines(&p, &t).is_empty());
    p.ring(Rect::new(0.0, 0.0, 8.0, 8.0), 4.0, 1.0, t.paper.alpha(0.18));
    assert!(outlines(&p, &t).is_empty(), "an icon stroke");
    p.ring(rect, 8.0, 1.0, t.paper.alpha(0.18));
    p.gradient_ring(rect, 8.0, 1.0, t.paper, t.paper.alpha(0.2), 180.0);
    assert_eq!(outlines(&p, &t).len(), 2);
}

#[test]
fn a_well_is_sunk_by_an_inner_shadow() {
    let t = theme("").unwrap();
    let mut p = Painter::new(300.0, 200.0);
    well(&mut p, &t, 1.0, Rect::new(10.0, 10.0, 200.0, 100.0), 12.0);
    let quads = quads(&p);
    let shade = quads.iter().find(|q| q.inset).unwrap();
    assert!(shade.c0[0] == 0.0 && shade.c0[3] > 0.0);
    assert!(shade.uv[1] > shade.rect[1], "the shadow falls from the top");
}

fn over(top: Color, under: Color) -> Color {
    under.mix(top.alpha(1.0), top.a).alpha(1.0)
}

fn luminance(c: Color) -> f32 {
    let linear = |v: f32| match v <= 0.04045 {
        true => v / 12.92,
        false => ((v + 0.055) / 1.055).powf(2.4),
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn text_stays_readable_on_glass_with_nothing_blurred_behind_it() {
    let t = theme("").unwrap();
    for behind in [Color::WHITE, Color::BLACK] {
        let tinted = over(named(&t, "tint"), behind);
        let pane = over(named(&t, "sheen"), tinted);
        let well = over(named(&t, "well"), pane);
        for (place, ground) in [("pane", pane), ("well", well)] {
            for (name, ink) in [
                ("text", t.paper),
                ("dim", t.paper.alpha(t.text.dim)),
                ("muted", named(&t, "muted")),
                ("critical", named(&t, "critical")),
            ] {
                let ratio = contrast(over(ink, ground), ground);
                assert!(ratio >= 4.5, "{name} on {place} over {behind:?}: {ratio}");
            }
        }
    }
    let selected = contrast(t.on_accent, t.accent);
    assert!(selected >= 4.5, "selected: {selected}");
}

#[test]
fn a_theme_setting_replaces_colours_and_radii() {
    let t = theme(
        r##"colors = { accent = "#ff0000" }
palette = { tint = "#10203080" }
radii = { panel = 4, row = 3, field = 2 }"##,
    )
    .unwrap();
    assert_eq!(t.accent, Color::hex(0xff0000));
    assert_eq!(named(&t, "tint"), Color::hex(0x102030).alpha(128.0 / 255.0));
    assert_eq!(t.radii.panel, 4.0);
    assert_eq!(t.frames.list_row.radius, Some(3.0));
    assert_eq!(t.text_input.radius, 2.0);
}

#[test]
fn a_theme_setting_from_before_still_loads() {
    for old in [
        r##"panel = { frame = { radius = 6.0 } }"##,
        r##"tokens = { type_scale = { title = 13.0 } }"##,
        r##"palette = { bar = "#e4e7eb80", window = "#eef0f3", titlebar = "#dde1e6" }"##,
    ] {
        theme(old).unwrap_or_else(|e| panic!("{old}: {e:#}"));
    }
}

#[test]
fn a_theme_setting_that_means_nothing_is_refused_by_name() {
    for (bad, named_in_error) in [
        ("nonsense = 1", "nonsense"),
        ("colors = { acent = \"#ffffff\" }", "colors.acent"),
        ("colors = { accent = \"red\" }", "colors.accent"),
        ("palette = { tnit = \"#ffffff\" }", "palette.tnit"),
        ("radii = { panel = -1 }", "radii.panel"),
    ] {
        let error = format!("{:#}", theme(bad).unwrap_err());
        assert!(error.contains(named_in_error), "{bad}: {error}");
    }
}
