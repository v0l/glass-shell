use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

use anyhow::Result;
use glass_bench::core::input::{Button, Event, KeyName, Mods};
use glass_bench::layer_run::{
    self, Anchor, Finished, Flow, Layer, LayerOptions, Options, OutputDesc, Target, WindowApp, Zone,
};
use glass_bench::{Painter, Renderer};

use crate::app;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dismissal {
    Outside { over_bars: bool },
    Stays,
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

    pub fn dismissal(self) -> Dismissal {
        match self {
            Surface::BarPanel | Surface::TrayMenu => Dismissal::Outside { over_bars: false },
            Surface::Launcher | Surface::PasswordPrompt => Dismissal::Outside { over_bars: true },
            Surface::BarStrip | Surface::Notifications | Surface::Overlay => Dismissal::Stays,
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

    pub fn deliver(&self, app: &mut dyn WindowApp) {
        if !self.asked() {
            return;
        }
        for down in [true, false] {
            app.input(Event::Key {
                key: KeyName::Escape,
                down,
                mods: Mods::default(),
                repeat: false,
            });
        }
    }
}

pub struct Dismissable<A> {
    pub app: A,
    closer: Closer,
    delivered: bool,
}

impl<A: WindowApp> WindowApp for Dismissable<A> {
    fn resized(&mut self, width: u32, height: u32, scale_factor: f64) {
        self.app.resized(width, height, scale_factor);
    }

    fn input(&mut self, event: Event) {
        self.app.input(event);
    }

    fn frame(&mut self, r: &mut Renderer, dt: f32, width: f32, height: f32) -> Painter {
        if !self.delivered && self.closer.asked() {
            self.delivered = true;
            self.closer.deliver(&mut self.app);
        }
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

struct Catcher {
    outside: Closer,
    done: Closer,
    shown: mpsc::Sender<()>,
    presented: bool,
    opaque: bool,
}

impl WindowApp for Catcher {
    fn input(&mut self, event: Event) {
        if let Event::PointerButton {
            button: Button::Left | Button::Right | Button::Middle,
            down: true,
        } = event
        {
            log::info!("click outside the popup, closing it");
            self.outside.ask();
        }
    }

    fn frame(&mut self, r: &mut Renderer, _: f32, width: f32, height: f32) -> Painter {
        if !r.translucent() && !self.opaque {
            self.opaque = true;
            log::warn!("this surface cannot be transparent, clicks outside will not close");
        }
        Painter::new(width, height)
    }

    fn after(&mut self, _: &mut Renderer, _: glass_bench::layer_run::FrameTimes) {
        self.presented = true;
    }

    fn set_wake(&mut self, wake: Wake) {
        self.done.wake_with(wake);
    }

    fn flow(&self) -> Flow {
        if self.presented {
            let _ = self.shown.send(());
        }
        if self.opaque || self.done.asked() {
            Flow::Exit
        } else {
            Flow::Continue
        }
    }
}

fn catch(
    over_bars: bool,
    software: bool,
    outside: Closer,
    done: Closer,
) -> std::thread::JoinHandle<()> {
    let (shown, ready) = mpsc::channel();
    let handle = std::thread::spawn(move || {
        let layer = LayerOptions {
            layer: Layer::Overlay,
            anchor: Anchor::all(),
            zone: if over_bars {
                Zone::Ignore
            } else {
                Zone::Respect
            },
            target: Target::Each,
            ..LayerOptions::default()
        };
        let run = app::or_software(software, |software| {
            let made = Arc::new(AtomicBool::new(false));
            let seen = made.clone();
            let (outside, done, shown) = (outside.clone(), done.clone(), shown.clone());
            let options = Options {
                title: "popup-catcher".into(),
                software,
                ..Options::default()
            };
            let run = layer_run::run(layer.clone(), options, move |_| {
                seen.store(true, Ordering::Release);
                Catcher {
                    outside: outside.clone(),
                    done: done.clone(),
                    shown: shown.clone(),
                    presented: false,
                    opaque: false,
                }
            });
            (run, made.load(Ordering::Acquire))
        });
        if let Err(e) = run {
            log::error!("popup catcher: {e:#}");
        }
    });
    let _ = ready.recv();
    handle
}

pub fn run<A: WindowApp + 'static>(
    surface: Surface,
    layer: LayerOptions,
    options: Options,
    closer: Closer,
    mut make: impl FnMut(Option<&OutputDesc>) -> A + 'static,
) -> Result<Finished<Dismissable<A>>> {
    let done = Closer::default();
    let catcher = match surface.dismissal() {
        Dismissal::Outside { over_bars } => Some(catch(
            over_bars,
            options.software,
            closer.clone(),
            done.clone(),
        )),
        Dismissal::Stays => None,
    };
    let finished = layer_run::run(layer, options, move |output| Dismissable {
        app: make(output),
        closer: closer.clone(),
        delivered: false,
    });
    done.ask();
    if let Some(catcher) = catcher
        && catcher.join().is_err()
    {
        log::error!("the popup catcher panicked");
    }
    finished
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
    fn every_layer_surface_says_how_it_closes() {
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
            let outside = surface.dismissal() != Dismissal::Stays;
            assert_eq!(text.contains("popup::run("), outside, "{surface:?}");
            assert_eq!(
                text.contains("KeyboardInteractivity::Exclusive"),
                outside,
                "{surface:?}"
            );
        }
    }
}
