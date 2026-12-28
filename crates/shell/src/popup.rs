use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use anyhow::Result;
use glass_bench::core::input::{Event, KeyName, Mods, Point};
use glass_bench::layer_run::{self, Finished, Flow, LayerOptions, Options, OutputDesc, WindowApp};
use glass_bench::{Painter, Renderer};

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
}

impl Surface {
    pub const ALL: [Surface; 7] = [
        Surface::BarStrip,
        Surface::BarPanel,
        Surface::TrayMenu,
        Surface::Launcher,
        Surface::PasswordPrompt,
        Surface::Notifications,
        Surface::Overlay,
    ];

    pub fn dismissible(self) -> bool {
        match self {
            Surface::BarPanel | Surface::TrayMenu | Surface::Launcher | Surface::PasswordPrompt => {
                true
            }
            Surface::BarStrip | Surface::Notifications | Surface::Overlay => false,
        }
    }

    pub fn source(self) -> &'static str {
        match self {
            Surface::BarStrip => "bar/src/main.rs",
            Surface::BarPanel | Surface::TrayMenu => "bar/src/popup.rs",
            Surface::Launcher => "launcher/src/main.rs",
            Surface::PasswordPrompt => "auth-agent/src/main.rs",
            Surface::Notifications => "notifications/src/main.rs",
            Surface::Overlay => "osd/src/main.rs",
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

pub struct Dismissable<A> {
    pub app: A,
    closer: Closer,
    delivered: bool,
    size: (f32, f32),
    pointer: Option<Point>,
}

impl<A: WindowApp> Dismissable<A> {
    pub fn new(app: A, closer: Closer) -> Dismissable<A> {
        Dismissable {
            app,
            closer,
            delivered: false,
            size: (0.0, 0.0),
            pointer: None,
        }
    }

    fn outside(&self) -> bool {
        let (width, height) = self.size;
        self.pointer
            .is_some_and(|p| p.x < 0.0 || p.y < 0.0 || p.x >= width || p.y >= height)
    }

    fn deliver(&mut self) {
        if self.delivered || !self.closer.asked() {
            return;
        }
        self.delivered = true;
        for down in [true, false] {
            self.app.input(Event::Key {
                key: KeyName::Escape,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
    }
}

impl<A: WindowApp> WindowApp for Dismissable<A> {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.size = (width as f32, height as f32);
        self.app.resized(width, height, scale_factor);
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
        self.app.input(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        self.deliver();
        self.app.frame(r, dt, width, height)
    }

    fn needs_redraw(&self) -> bool {
        self.app.needs_redraw() || (!self.delivered && self.closer.asked())
    }

    fn wait_ms(&self) -> u64 {
        self.app.wait_ms()
    }

    fn set_wake(&mut self, wake: Wake) {
        self.closer.wake_with(wake.clone());
        self.app.set_wake(wake);
    }

    fn flow(&self) -> Flow {
        self.app.flow()
    }
}

pub fn run<A: WindowApp + 'static>(
    layer: LayerOptions,
    options: Options,
    closer: Closer,
    mut make: impl FnMut(Option<&OutputDesc>) -> A + 'static,
) -> Result<Finished<Dismissable<A>>> {
    layer_run::run(layer, options, move |output| {
        Dismissable::new(make(output), closer.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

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
