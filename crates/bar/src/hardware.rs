use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use ddc::{Ddc, Edid};
use glass_shell::backlight;
use glass_shell::power::{self, Logind};
use mpris::{PlaybackStatus, PlayerFinder};
use ppd::PpdProxyBlocking;
use zbus::blocking::Connection;

use crate::devices::{Backend, Media, Player, Profiles, Screen, Screens, Skipped, Via};
use crate::session::Power;

const LUMINANCE: u8 = 0x10;
const DISPLAY_CLASS: &str = "0x03";
const BUILT_IN: [&str; 3] = ["eDP", "LVDS", "DSI"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bus {
    pub number: u32,
    pub connector: Option<String>,
}

fn bus_number(name: &str) -> Option<u32> {
    name.strip_prefix("i2c-")?.parse().ok()
}

fn names(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned()))
        .collect();
    all.sort();
    all
}

fn word(file: PathBuf) -> String {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub fn monitor_buses(sysfs: &Path) -> Vec<Bus> {
    let drm = sysfs.join("class/drm");
    let mut buses: Vec<Bus> = Vec::new();
    let mut idle = Vec::new();
    for entry in names(&drm) {
        let Some((_, connector)) = entry.split_once('-') else {
            continue;
        };
        let dir = drm.join(&entry);
        let linked = std::fs::read_link(dir.join("ddc"))
            .ok()
            .and_then(|to| bus_number(to.file_name()?.to_str()?));
        let own = names(&dir).into_iter().filter_map(|n| bus_number(&n));
        let all = linked.into_iter().chain(own);
        let built_in = BUILT_IN.iter().any(|kind| connector.starts_with(kind));
        if built_in || word(dir.join("status")) != "connected" {
            idle.extend(all);
            continue;
        }
        buses.extend(all.map(|number| Bus {
            number,
            connector: Some(connector.to_string()),
        }));
    }
    let adapters = sysfs.join("class/i2c-adapter");
    for name in names(&adapters) {
        let Some(number) = bus_number(&name) else {
            continue;
        };
        let parent = adapters.join(&name).join("device/class");
        if word(parent).starts_with(DISPLAY_CLASS) && !idle.contains(&number) {
            buses.push(Bus {
                number,
                connector: None,
            });
        }
    }
    let mut seen = Vec::new();
    buses.retain(|b| {
        let new = !seen.contains(&b.number);
        seen.push(b.number);
        new
    });
    buses
}

fn raw(percent: u32, max: u32) -> u32 {
    let raw = (u64::from(percent.min(100)) * u64::from(max) + 50) / 100;
    u32::try_from(raw).unwrap_or(max)
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1/session/auto"
)]
trait Session {
    fn set_brightness(&self, subsystem: &str, name: &str, brightness: u32) -> zbus::Result<()>;
}

#[derive(Clone, Debug)]
struct Monitor {
    bus: u32,
    name: String,
    percent: u32,
    max: u16,
}

pub struct Hardware {
    sysfs: PathBuf,
    dev: PathBuf,
    backlight: String,
    monitors: Vec<Monitor>,
    skipped: Vec<Skipped>,
}

fn open(dev: &Path, bus: u32) -> Result<ddc_i2c::I2cDeviceDdc> {
    let node = dev.join(format!("i2c-{bus}"));
    ddc_i2c::from_i2c_device(&node).with_context(|| format!("open {}", node.display()))
}

fn luminance(dev: &Path, bus: u32) -> Result<(Vec<u8>, u32, u16)> {
    let mut monitor = open(dev, bus)?;
    let mut edid = vec![0; 128];
    monitor
        .read_edid(0, &mut edid)
        .map_err(|e| anyhow!("no monitor answered on i2c-{bus}: {e}"))?;
    let value = monitor
        .get_vcp_feature(LUMINANCE)
        .map_err(|e| anyhow!("no DDC brightness on i2c-{bus}: {e}"))?;
    let max = value.maximum();
    if max == 0 {
        bail!("i2c-{bus} reports a brightness range of 0");
    }
    let percent = (u32::from(value.value()) * 100 + u32::from(max) / 2) / u32::from(max);
    Ok((edid, percent.min(100), max))
}

impl Hardware {
    pub fn new(sysfs: PathBuf, dev: PathBuf, backlight: String) -> Hardware {
        Hardware {
            sysfs,
            dev,
            backlight,
            monitors: Vec::new(),
            skipped: Vec::new(),
        }
    }

    fn look(&mut self) {
        self.monitors.clear();
        self.skipped.clear();
        let mut seen = Vec::new();
        for bus in monitor_buses(&self.sysfs) {
            let name = bus
                .connector
                .unwrap_or_else(|| format!("Monitor on i2c-{}", bus.number));
            match luminance(&self.dev, bus.number) {
                Ok((edid, ..)) if seen.contains(&edid) => {}
                Ok((edid, percent, max)) => {
                    seen.push(edid);
                    self.monitors.push(Monitor {
                        bus: bus.number,
                        name,
                        percent,
                        max,
                    });
                }
                Err(e) => {
                    let why = format!("{e:#}");
                    log::info!("no brightness for {name}: {why}");
                    self.skipped.push(Skipped { name, why });
                }
            }
        }
    }
}

fn player(found: &mpris::Player) -> Player {
    let metadata = found.get_metadata().unwrap_or_default();
    Player {
        id: found.bus_name().to_string(),
        name: found.identity().to_string(),
        title: metadata.title().unwrap_or_default().to_string(),
        artist: metadata.artists().unwrap_or_default().join(", "),
        playing: matches!(found.get_playback_status(), Ok(PlaybackStatus::Playing)),
        can_previous: found.can_go_previous().unwrap_or(false),
        can_toggle: found.can_pause().unwrap_or(false) || found.can_play().unwrap_or(false),
        can_next: found.can_go_next().unwrap_or(false),
    }
}

fn players() -> Result<Vec<mpris::Player>> {
    PlayerFinder::new()
        .map_err(|e| anyhow!("connect to the session bus: {e}"))?
        .find_all()
        .map_err(|e| anyhow!("list media players: {e}"))
}

fn daemon() -> Result<PpdProxyBlocking<'static>> {
    let bus = Connection::system().context("connect to the system bus")?;
    PpdProxyBlocking::builder(&bus)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .context("reach power-profiles-daemon")
}

fn absent(error: &zbus::Error) -> bool {
    let text = error.to_string();
    text.contains("ServiceUnknown") || text.contains("NameHasNoOwner")
}

impl Backend for Hardware {
    fn screens(&mut self, look_again: bool) -> Result<Screens> {
        if look_again {
            self.look();
        }
        let plan = backlight::plan(&self.sysfs, &self.backlight)?;
        let panel = plan.chosen.map(|d| Screen {
            id: format!("backlight:{}", d.name),
            percent: d.percent(),
            name: "Built-in screen".into(),
            via: Via::Backlight,
        });
        let monitors = self.monitors.iter().map(|m| Screen {
            id: format!("ddc:{}", m.bus),
            name: m.name.clone(),
            percent: m.percent,
            via: Via::Ddc,
        });
        Ok(Screens {
            found: panel.into_iter().chain(monitors).collect(),
            skipped: self.skipped.clone(),
        })
    }

    fn set_brightness(&mut self, id: &str, percent: u32) -> Result<()> {
        if let Some(name) = id.strip_prefix("backlight:") {
            let device = backlight::plan(&self.sysfs, name)?
                .chosen
                .with_context(|| format!("backlight {name} is gone"))?;
            let bus = Connection::system().context("connect to the system bus")?;
            return SessionProxyBlocking::new(&bus)?
                .set_brightness("backlight", name, raw(percent, device.max).max(1))
                .context("ask logind to set the brightness");
        }
        let monitor = self
            .monitors
            .iter_mut()
            .find(|m| id == format!("ddc:{}", m.bus))
            .with_context(|| format!("no screen {id}"))?;
        let value = raw(percent, u32::from(monitor.max));
        open(&self.dev, monitor.bus)?
            .set_vcp_feature(LUMINANCE, u16::try_from(value)?)
            .map_err(|e| anyhow!("set the brightness over DDC: {e}"))?;
        monitor.percent = percent.min(100);
        Ok(())
    }

    fn profiles(&mut self) -> Result<Option<Profiles>> {
        let daemon = daemon()?;
        let active = match daemon.active_profile() {
            Ok(active) => active,
            Err(e) if absent(&e) => return Ok(None),
            Err(e) => return Err(e).context("read the power profile"),
        };
        let offered = daemon.profiles().context("list the power profiles")?;
        Ok(Some(Profiles {
            active,
            offered: offered.into_iter().map(|p| p.profile).collect(),
        }))
    }

    fn set_profile(&mut self, name: &str) -> Result<()> {
        daemon()?
            .set_active_profile(name.to_string())
            .context("set the power profile")
    }

    fn players(&mut self) -> Result<Vec<Player>> {
        Ok(players()?.iter().map(player).collect())
    }

    fn media(&mut self, id: &str, what: Media) -> Result<()> {
        let found = players()?
            .into_iter()
            .find(|p| p.bus_name() == id)
            .with_context(|| format!("{id} is gone"))?;
        match what {
            Media::Previous => found.previous(),
            Media::Toggle => found.play_pause(),
            Media::Next => found.next(),
        }
        .map_err(|e| anyhow!("{e}"))
    }

    fn actions(&mut self) -> Result<Vec<Power>> {
        let can = power::possible()?;
        let session = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
        Ok(Power::ALL
            .into_iter()
            .filter(|action| match action {
                Power::Lock => true,
                Power::LogOut => session,
                Power::Suspend => can.contains(&Logind::Suspend),
                Power::Reboot => can.contains(&Logind::Reboot),
                Power::ShutDown => can.contains(&Logind::PowerOff),
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(file: PathBuf, text: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[test]
    fn only_buses_that_can_carry_an_external_monitor_are_probed() {
        let root = tempfile::tempdir().unwrap();
        let drm = root.path().join("class/drm");
        for (connector, status, bus) in [
            ("card0-DP-1", "connected", 3),
            ("card0-DP-2", "disconnected", 4),
            ("card0-eDP-1", "connected", 5),
        ] {
            write(drm.join(connector).join("status"), status);
            std::fs::create_dir_all(drm.join(connector).join(format!("i2c-{bus}"))).unwrap();
        }
        write(drm.join("card0-HDMI-A-1/status"), "connected");
        std::os::unix::fs::symlink("../../../i2c-7", drm.join("card0-HDMI-A-1/ddc")).unwrap();
        for (bus, class) in [
            (0, "0x0c0500"),
            (3, "0x030000"),
            (4, "0x030000"),
            (9, "0x030000"),
        ] {
            let dir = root.path().join(format!("class/i2c-adapter/i2c-{bus}"));
            write(dir.join("device/class"), class);
        }
        let found: Vec<_> = monitor_buses(root.path())
            .into_iter()
            .map(|b| (b.number, b.connector))
            .collect();
        assert_eq!(
            found,
            [
                (3, Some("DP-1".into())),
                (7, Some("HDMI-A-1".into())),
                (9, None)
            ]
        );
    }

    #[test]
    fn a_percent_lands_inside_any_range() {
        for max in [1, 7, 100, 255, u32::MAX] {
            assert_eq!(raw(0, max), 0);
            assert_eq!(raw(100, max), max);
            assert_eq!(raw(250, max), max);
        }
        assert_eq!(raw(50, 255), 128);
    }
}
