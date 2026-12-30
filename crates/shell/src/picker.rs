use glasswork::widgets::{Id, MenuMark, MenuRow, Query, Responses, Space, Tree};

pub struct Picker {
    pub anchor: Id,
    pub menu: Id,
    pub list: Id,
    pub row: fn(usize) -> Id,
    pub selected: usize,
    pub height: f32,
}

pub fn picker(t: &mut Tree, seen: &Responses, q: &Query, picker: &Picker, options: &[&str]) {
    let m = t.metrics;
    let anchor = seen.get(picker.anchor).rect;
    let fit = ((picker.height - anchor.bottom() - m.space(Space::Sm)) / m.menu_row_h).floor();
    let rows = (fit.max(1.0) as usize).min(options.len());
    let (lo, hi) = q.window(picker.list, options.len(), m.menu_row_h);
    t.menu(picker.menu, picker.anchor);
    t.panel().pad(Space::Xs).w(anchor.w);
    t.vlist(picker.list, options.len(), m.menu_row_h, (lo, hi))
        .h(m.menu_row_h * rows as f32);
    for (at, name) in options.iter().enumerate().take(hi).skip(lo) {
        let mark = match at == picker.selected {
            true => MenuMark::Check(true),
            false => MenuMark::None,
        };
        let row = MenuRow {
            mark,
            ..MenuRow::new(name)
        };
        t.menu_row((picker.row)(at), row);
    }
    t.end();
    t.end();
    t.end();
}
