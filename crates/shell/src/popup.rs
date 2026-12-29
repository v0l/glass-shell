use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use glass_bench::core::input::{Event, KeyName, Mods, Point};
use glass_bench::layer_run::{
    self, Anchor, Finished, Flow, LayerOptions, Margins, Options, OutputDesc, Warm, WindowApp, Zone,
};
use glass_bench::render::FontSet;
use glass_bench::{Painter, Rect, Renderer, Theme};

pub type Wake = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    BarStrip,
    BarPanel,
    TrayMenu,
    Launcher,
    PasswordPrompt,
    Notifications,
    Overlay,
    LockProbe,
}

impl Surface {
    pub const ALL: [Surface; 8] = [
        Surface::BarStrip,
        Surface::BarPanel,
        Surface::TrayMenu,
        Surface::Launcher,
        Surface::PasswordPrompt,
        Surface::Notifications,
        Surface::Overlay,
        Surface::LockProbe,
    ];

    pub fn dismissible(self) -> bool {
        match self {
            Surface::BarPanel | Surface::TrayMenu | Surface::Launcher | Surface::PasswordPrompt => {
                true
            }
            Surface::BarStrip | Surface::Notifications | Surface::Overlay | Surface::LockProbe => {
                false
            }
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Surface::BarStrip => "bar/src/strip.rs",
            Surface::BarPanel | Surface::TrayMenu => "bar/src/popup.rs",
            Surface::Launcher => "launcher/src/main.rs",
            Surface::PasswordPrompt => "auth-agent/src/main.rs",
            Surface::Notifications => "notifications/src/main.rs",
            Surface::Overlay => "osd/src/main.rs",
            Surface::LockProbe => "lock/src/main.rs",
        }
    }
}

#[derive(Clone, Default)]
pub struct Closer(Arc<Shared>);

#[derive(Default)]
struct Shared {
    asked: AtomicBool,
    wake: Mutex<Option<Wake>>,
}

impl Closer {
    pub fn ask(&self) {
        self.0.asked.store(true, Ordering::Release);
        if let Some(wake) = self
            .0
            .wake
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            wake();
        }
    }

    pub fn asked(&self) -> bool {
        self.0.asked.load(Ordering::Acquire)
    }

    fn wake_with(&self, wake: Wake) {
        *self.0.wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }
}

pub trait Content: WindowApp {
    fn draw(&mut self, r: &mut Renderer, dt: f32, p: &mut Painter, width: f32, height: f32);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Inset(Margins),
    Centred { size: (u32, u32), scrim: f32 },
}

impl Place {
    pub fn rect(self, surface: (f32, f32), factor: f32) -> Rect {
        let (width, height) = surface;
        match self {
            Place::Inset(m) => {
                let px = |v: i32| (v as f32 * factor).round();
                Rect::new(
                    px(m.left),
                    px(m.top),
                    (width - px(m.left) - px(m.right)).max(1.0),
                    (height - px(m.top) - px(m.bottom)).max(1.0),
                )
            }
            Place::Centred { size, .. } => {
                let w = (size.0 as f32 * factor).round().min(width);
                let h = (size.1 as f32 * factor).round().min(height);
                Rect::new(
                    ((width - w) * 0.5).round(),
                    ((height - h) * 0.5).round(),
                    w,
                    h,
                )
            }
        }
    }

    pub fn layer(self, layer: LayerOptions) -> LayerOptions {
        match self {
            Place::Inset(bleed) => layer.with_bleed(bleed),
            Place::Centred { .. } => LayerOptions {
                anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                size: (0, 0),
                zone: Zone::Ignore,
                ..layer
            },
        }
    }
}

pub struct Placed<A> {
    pub app: A,
    place: Place,
    backdrop: glass_bench::Color,
    shade: glass_bench::Color,
    surface: (u32, u32),
    factor: f64,
    opaque: bool,
}

impl<A: Content> Placed<A> {
    pub fn new(app: A, place: Place, theme: &Theme) -> Placed<A> {
        Placed {
            app,
            place,
            backdrop: theme.ink,
            shade: theme.ink,
            surface: (1, 1),
            factor: 1.0,
            opaque: false,
        }
    }

    pub fn rect(&self) -> Rect {
        let surface = (self.surface.0 as f32, self.surface.1 as f32);
        match self.place {
            Place::Inset(_) if self.opaque => Rect::new(0.0, 0.0, surface.0, surface.1),
            place => place.rect(surface, self.factor as f32),
        }
    }

    fn follow_app(&mut self) {
        if let Some(wanted) = self.app.wanted_size()
            && let Place::Centred { size, .. } = &mut self.place
            && *size != wanted
        {
            *size = wanted;
            self.size_app();
        }
    }

    fn size_app(&mut self) {
        let inner = self.rect();
        self.app
            .resized(inner.w as u32, inner.h as u32, self.factor);
    }
}

impl<A: Content> WindowApp for Placed<A> {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.surface = (width, height);
        self.factor = scale_factor;
        self.size_app();
    }

    fn input(&mut self, event: Event) {
        let shift = |at: Point, inner: Rect| Point {
            x: at.x - inner.x,
            y: at.y - inner.y,
        };
        let event = match event {
            Event::PointerMoved(at) => Event::PointerMoved(shift(at, self.rect())),
            Event::Touch { id, phase, at } => Event::Touch {
                id,
                phase,
                at: shift(at, self.rect()),
            },
            other => other,
        };
        self.app.input(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        if self.opaque == r.translucent() {
            self.opaque = !r.translucent();
            self.size_app();
        }
        self.follow_app();
        let inner = self.rect();
        let mut p = Painter::new(width, height);
        let whole = Rect::new(0.0, 0.0, width, height);
        match self.place {
            Place::Centred { scrim, .. } if !self.opaque => {
                p.fill(whole, 0.0, glass_bench::Color::BLACK.alpha(scrim));
            }
            Place::Inset(_) if !self.opaque => {}
            Place::Centred { .. } => p.fill(whole, 0.0, self.shade),
            _ => p.fill(whole, 0.0, self.backdrop),
        }
        p.push_translate(inner.x, inner.y);
        self.app.draw(r, dt, &mut p, inner.w, inner.h);
        p.pop_transform();
        p
    }

    fn needs_redraw(&self) -> bool {
        self.app.needs_redraw()
    }

    fn wait_ms(&self) -> u64 {
        self.app.wait_ms()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.app.set_wake(wake);
    }

    fn wanted_size(&mut self) -> Option<(u32, u32)> {
        match self.place {
            Place::Inset(_) => self.app.wanted_size(),
            Place::Centred { .. } => None,
        }
    }

    fn flow(&self) -> Flow {
        self.app.flow()
    }
}

pub struct Dismissable<A> {
    pub placed: Placed<A>,
    closer: Closer,
    delivered: bool,
    pointer: Option<Point>,
}

impl<A: Content> Dismissable<A> {
    pub fn new(placed: Placed<A>, closer: Closer) -> Dismissable<A> {
        Dismissable {
            placed,
            closer,
            delivered: false,
            pointer: None,
        }
    }

    pub fn app(&self) -> &A {
        &self.placed.app
    }

    fn outside(&self) -> bool {
        let inner = self.placed.rect();
        self.pointer.is_some_and(|p| !inner.contains(p.x, p.y))
    }

    fn deliver(&mut self) {
        if self.delivered || !self.closer.asked() {
            return;
        }
        self.delivered = true;
        for down in [true, false] {
            self.placed.input(Event::Key {
                key: KeyName::Escape,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
    }
}

impl<A: Content> WindowApp for Dismissable<A> {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.placed.resized(width, height, scale_factor);
    }

    fn wanted_size(&mut self) -> Option<(u32, u32)> {
        self.placed.wanted_size()
    }

    fn input(&mut self, event: Event) {
        match event {
            Event::PointerMoved(at) => self.pointer = Some(at),
            Event::PointerLeft => self.pointer = None,
            Event::PointerButton { down: true, .. } if self.outside() => {
                log::info!("click outside the popup, closing it");
                self.closer.ask();
                self.deliver();
                return;
            }
            _ => {}
        }
        self.placed.input(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.deliver();
        self.placed.frame(r, dt, width, height)
    }

    fn needs_redraw(&self) -> bool {
        self.placed.needs_redraw() || (!self.delivered && self.closer.asked())
    }

    fn wait_ms(&self) -> u64 {
        self.placed.wait_ms()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.closer.wake_with(wake.clone());
        self.placed.set_wake(wake);
    }

    fn flow(&self) -> Flow {
        self.placed.flow()
    }
}

pub fn surface<A: WindowApp + 'static>(
    layer: LayerOptions,
    options: Options,
    warm: &Warm,
    make: impl FnMut(Option<&OutputDesc>) -> A + 'static,
) -> Result<Finished<A>> {
    layer_run::run_warm(layer, options, FontSet::bundled(), warm, make)
}

pub fn run<A: Content + 'static>(
    layer: LayerOptions,
    options: Options,
    (place, theme): (Place, Theme),
    warm: &Warm,
    closer: Closer,
    mut make: impl FnMut(Option<&OutputDesc>) -> A + 'static,
) -> Result<Finished<Dismissable<A>>> {
    surface(place.layer(layer), options, warm, move |output| {
        Dismissable::new(Placed::new(make(output), place, &theme), closer.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use glass_bench::core::input::TouchPhase;
    use std::path::Path;

    struct Seen(Vec<(f32, f32)>);

    impl WindowApp for Seen {
        fn wanted_size(&mut self) -> Option<(u32, u32)> {
            Some((300, self.0.len() as u32))
        }

        fn input(&mut self, event: Event) {
            match event {
                Event::PointerMoved(at) | Event::Touch { at, .. } => self.0.push((at.x, at.y)),
                _ => {}
            }
        }

        fn frame(&mut self, _: &mut Renderer, _: f32, width: f32, height: f32) -> Painter {
            Painter::new(width, height)
        }
    }

    impl Content for Seen {
        fn draw(&mut self, _: &mut Renderer, _: f32, _: &mut Painter, _: f32, _: f32) {}
    }

    #[test]
    fn pointer_and_touch_land_in_the_panel_and_not_its_shadow() {
        let theme = crate::theme::theme("").unwrap();
        let place = Place::Inset(crate::theme::bleed(&theme));
        let mut placed = Placed::new(Seen(Vec::new()), place, &theme);
        placed.resized(400, 300, 1.0);
        let panel = placed.rect();
        let at = Point {
            x: panel.x + 5.0,
            y: panel.y + 7.0,
        };
        placed.input(Event::PointerMoved(at));
        placed.input(Event::Touch {
            id: 1,
            phase: TouchPhase::Started,
            at,
        });
        assert_eq!(placed.app.0, [(5.0, 7.0), (5.0, 7.0)]);
    }

    #[test]
    fn a_wrapped_app_can_still_resize_its_surface() {
        let theme = crate::theme::theme("").unwrap();
        let place = Place::Inset(crate::theme::bleed(&theme));
        let mut placed = Placed::new(Seen(Vec::new()), place, &theme);
        assert_eq!(placed.wanted_size(), Some((300, 0)));
        let mut dismissable = Dismissable::new(placed, Closer::default());
        assert_eq!(dismissable.wanted_size(), Some((300, 0)));
        let centred = Place::Centred {
            size: (300, 200),
            scrim: 0.5,
        };
        let mut placed = Placed::new(Seen(Vec::new()), centred, &theme);
        assert_eq!(placed.wanted_size(), None);
    }

    fn sources(dir: &Path, found: &mut Vec<(String, String)>, crates: &Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found, crates);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let name = path.strip_prefix(crates).unwrap().display().to_string();
                found.push((name, std::fs::read_to_string(&path).unwrap()));
            }
        }
    }

    #[test]
    fn every_layer_surface_says_whether_it_can_be_dismissed() {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut found = Vec::new();
        for member in std::fs::read_dir(crates).unwrap() {
            sources(&member.unwrap().path().join("src"), &mut found, crates);
        }
        let mut made: Vec<&str> = found
            .iter()
            .filter(|(name, text)| name != "shell/src/popup.rs" && text.contains("LayerOptions {"))
            .map(|(name, _)| name.as_str())
            .collect();
        made.sort();
        let mut listed: Vec<&str> = Surface::ALL.iter().map(|s| s.source()).collect();
        listed.sort();
        listed.dedup();
        assert_eq!(made, listed);
        for surface in Surface::ALL {
            let text = &found.iter().find(|(n, _)| n == surface.source()).unwrap().1;
            let dismissible = surface.dismissible();
            assert_eq!(text.contains("popup::run("), dismissible, "{surface:?}");
            assert_eq!(
                text.contains("KeyboardInteractivity::Exclusive"),
                dismissible,
                "{surface:?}"
            );
        }
    }
}
