use std::time::Duration;

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, TrayMethods};
use tokio::sync::mpsc::UnboundedSender;

pub struct Probe(pub UnboundedSender<String>);

impl Probe {
    fn say(&self, what: impl Into<String>) {
        let what = what.into();
        println!("{what}");
        let _ = self.0.send(what);
    }
}

impl ksni::Tray for Probe {
    fn id(&self) -> String {
        "glass-shell-probe".into()
    }

    fn title(&self) -> String {
        "Probe".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        let side = 22;
        let mut data = Vec::new();
        for y in 0..side {
            for x in 0..side {
                let (dx, dy) = (x - side / 2, y - side / 2);
                let alpha = if dx * dx + dy * dy < 100 { 255 } else { 0 };
                data.extend([alpha, 0x5f, 0xc8, 0x9a]);
            }
        }
        vec![Icon {
            width: side,
            height: side,
            data,
        }]
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.say("activate");
    }

    fn secondary_activate(&mut self, _x: i32, _y: i32) {
        self.say("secondary");
    }

    fn scroll(&mut self, delta: i32, _orientation: ksni::Orientation) {
        self.say(format!("scroll {delta}"));
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "_Open probe".into(),
                activate: Box::new(|this: &mut Probe| this.say("open")),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Greyed out".into(),
                enabled: false,
                ..Default::default()
            }
            .into(),
        ]
    }
}

#[tokio::main]
#[allow(dead_code)]
async fn main() -> Result<(), ksni::Error> {
    let (send, mut said) = tokio::sync::mpsc::unbounded_channel();
    let handle = Probe(send).assume_sni_available(true).spawn().await?;
    while !handle.is_closed() {
        let _ = tokio::time::timeout(Duration::from_secs(1), said.recv()).await;
    }
    Ok(())
}
