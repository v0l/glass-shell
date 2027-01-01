use std::path::Path;

use anyhow::{Context, Result, anyhow};
use kobject_uevent::UEvent;
use netlink_sys::{Socket, SocketAddr, protocols::NETLINK_KOBJECT_UEVENT};
use serde::Serialize;

const SUBSYSTEM: &str = "backlight";
const KERNEL_GROUP: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Firmware,
    Platform,
    Raw,
    Unknown,
}

impl Kind {
    fn of(text: &str) -> Kind {
        match text {
            "firmware" => Kind::Firmware,
            "platform" => Kind::Platform,
            "raw" => Kind::Raw,
            _ => Kind::Unknown,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Device {
    pub name: String,
    pub kind: Kind,
    pub brightness: u32,
    pub max: u32,
}

impl Device {
    pub fn percent(&self) -> u32 {
        let max = u64::from(self.max.max(1));
        let percent = (u64::from(self.brightness) * 100 + max / 2) / max;
        u32::try_from(percent).unwrap_or(u32::MAX)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Rejected {
    pub name: String,
    pub why: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub chosen: Option<Device>,
    pub rejected: Vec<Rejected>,
}

fn text(file: &Path) -> Result<String> {
    let read = std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?;
    Ok(read.trim().to_string())
}

fn number(file: &Path) -> Result<u32> {
    text(file)?
        .parse()
        .with_context(|| format!("number in {}", file.display()))
}

fn device(dir: &Path, name: &str) -> Result<Device> {
    let max = number(&dir.join("max_brightness"))?;
    if max == 0 {
        return Err(anyhow!("max_brightness is 0"));
    }
    Ok(Device {
        name: name.to_string(),
        kind: Kind::of(&text(&dir.join("type")).unwrap_or_default()),
        brightness: number(&dir.join("brightness"))?,
        max,
    })
}

pub fn plan(sysfs: &Path, wanted: &str) -> Result<Plan> {
    let class = sysfs.join("class").join(SUBSYSTEM);
    let entries = match std::fs::read_dir(&class) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Plan::default()),
        Err(e) => return Err(e).with_context(|| format!("list {}", class.display())),
    };
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("list {}", class.display()))?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    let mut plan = Plan::default();
    let mut usable = Vec::new();
    for name in names {
        if !wanted.is_empty() && name != wanted {
            plan.rejected.push(Rejected {
                name,
                why: format!("osd.backlight names {wanted}"),
            });
            continue;
        }
        match device(&class.join(&name), &name) {
            Ok(d) => usable.push(d),
            Err(e) => plan.rejected.push(Rejected {
                name,
                why: format!("{e:#}"),
            }),
        }
    }
    usable.sort_by_key(|d| d.kind);
    let mut usable = usable.into_iter();
    plan.chosen = usable.next();
    if let Some(chosen) = &plan.chosen {
        plan.rejected.extend(usable.map(|d| Rejected {
            why: format!(
                "{:?} after {} ({:?}): firmware, then platform, then raw",
                d.kind, chosen.name, chosen.kind
            ),
            name: d.name,
        }));
    }
    Ok(plan)
}

pub fn concerns_backlight(packet: &[u8]) -> bool {
    match UEvent::from_netlink_packet(packet) {
        Ok(event) => event.subsystem == SUBSYSTEM,
        Err(e) => {
            log::debug!("unread uevent: {e}");
            false
        }
    }
}

pub fn follow(sysfs: &Path, wanted: &str, mut seen: impl FnMut(Plan)) -> Result<()> {
    let mut socket =
        Socket::new(NETLINK_KOBJECT_UEVENT).context("open the kernel uevent socket")?;
    socket
        .bind(&SocketAddr::new(0, KERNEL_GROUP))
        .context("listen for kernel uevents")?;
    seen(plan(sysfs, wanted)?);
    loop {
        match socket.recv_from_full() {
            Ok((packet, _)) if concerns_backlight(&packet) => {}
            Ok(_) => continue,
            Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => {
                log::warn!("uevents were dropped, reading the backlight again");
            }
            Err(e) => return Err(e).context("wait for a kernel uevent"),
        }
        seen(plan(sysfs, wanted)?);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(devices: &[(&str, &str, &str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        for (name, kind, brightness, max) in devices {
            let dir = root.path().join("class/backlight").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("type"), format!("{kind}\n")).unwrap();
            std::fs::write(dir.join("brightness"), format!("{brightness}\n")).unwrap();
            std::fs::write(dir.join("max_brightness"), format!("{max}\n")).unwrap();
        }
        root
    }

    #[test]
    fn every_mix_of_devices_picks_by_kind_or_says_why_not() {
        const KINDS: [&str; 4] = ["firmware", "platform", "raw", "vendor"];
        for present in 0..1u32 << KINDS.len() {
            for max in ["0", "1", "255", "4294967295", "junk"] {
                let devices: Vec<_> = KINDS
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| present & (1 << i) != 0)
                    .map(|(_, kind)| (*kind, *kind, "1", max))
                    .collect();
                let root = fake(&devices);
                let found = plan(root.path(), "").unwrap();
                let usable = !matches!(max, "0" | "junk");
                let first = devices.first().filter(|_| usable).map(|d| d.0);
                assert_eq!(
                    found.chosen.as_ref().map(|d| d.name.as_str()),
                    first,
                    "{present:04b} {max}"
                );
                assert_eq!(
                    found.rejected.len() + usize::from(found.chosen.is_some()),
                    devices.len()
                );
                assert!(found.rejected.iter().all(|r| !r.why.is_empty()));
                if let Some(d) = found.chosen {
                    assert!(d.percent() <= 100);
                }
            }
        }
    }

    #[test]
    fn a_named_device_wins_and_a_missing_one_is_not_replaced() {
        let root = fake(&[
            ("acpi", "firmware", "3", "10"),
            ("gpu", "raw", "32768", "65535"),
        ]);
        let named = plan(root.path(), "gpu").unwrap().chosen.unwrap();
        assert_eq!((named.name.as_str(), named.percent()), ("gpu", 50));
        let missing = plan(root.path(), "nope").unwrap();
        assert_eq!(missing.chosen, None);
        assert_eq!(missing.rejected.len(), 2);
    }

    #[test]
    fn a_machine_without_a_backlight_has_an_empty_plan() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(plan(root.path(), "").unwrap(), Plan::default());
    }

    #[test]
    fn only_backlight_uevents_count() {
        let packet = |subsystem: &str| {
            format!(
                "change@/devices/x/{subsystem}/y\0ACTION=change\0DEVPATH=/devices/x/{subsystem}/y\0\
                 SUBSYSTEM={subsystem}\0SOURCE=hotkey\0SEQNUM=7\0"
            )
        };
        assert!(concerns_backlight(packet("backlight").as_bytes()));
        assert!(!concerns_backlight(packet("power_supply").as_bytes()));
        assert!(!concerns_backlight(b"libudev\0\xfe\xed\xca\xfe"));
    }
}
