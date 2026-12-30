use glasswork::widgets::{Align, Id, Role, Space, Tree, Ui};
use glasswork::{Painter, Rect};
use jiff::Zoned;

use crate::clock::clock_text;
use crate::theme::{self, Panel};

const COLUMN: f32 = 0.75;

pub struct Head<'a> {
    pub width: u32,
    pub clock: &'a str,
    pub date: &'a str,
    pub now: &'a Zoned,
}

pub fn card() -> Id {
    Id::new("card")
}

pub fn field() -> Id {
    Id::new("password")
}

pub fn screen(t: &mut Tree, head: &Head, height: f32, body: impl FnOnce(&mut Tree)) {
    t.col().align(Align::Center);
    t.spacer().flex(1.0);
    t.list_row(card())
        .effects(theme::inert_style())
        .w(head.width as f32)
        .h(height)
        .pad(Space::Lg)
        .passive();
    t.col().flex(1.0).gap(Space::Md).align(Align::Center);
    t.label(&clock_text(head.clock, head.now))
        .role(Role::Display);
    t.label(&clock_text(head.date, head.now)).dim();
    body(t);
    t.end();
    t.end();
    t.spacer().flex(1.0);
    t.end();
}

pub fn column(t: &mut Tree, head: &Head, body: impl FnOnce(&mut Tree)) {
    t.col()
        .align(Align::Stretch)
        .gap(Space::Sm)
        .w(head.width as f32 * COLUMN);
    body(t);
    t.end();
}

pub fn panel(ui: &Ui, p: &mut Painter) -> Panel {
    let factor = ui.scale.factor;
    let rect: Rect = ui.responses.get(card()).rect.scaled(factor);
    let panel = Panel::fill(p, &ui.look.theme, factor, true, rect);
    p.snapshot_backdrop();
    panel
}

pub fn failed(ui: &Ui, p: &mut Painter, panel: &Panel) {
    panel.ring(p, theme::named(&ui.look.theme, "critical"));
}
