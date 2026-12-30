use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use amdgpu_sysfs::gpu_handle::GpuHandle;
use anyhow::{Context, Result};
use nvml_wrapper::Nvml;
use nvml_wrapper::enum_wrappers::device::{TemperatureSensor, TemperatureThreshold};
use serde::{Deserialize, Serialize};
use sysinfo::{Components, MINIMUM_CPU_UPDATE_INTERVAL, System};

use crate::state::{Hub, Reading};

pub const EVERY: Duration = Duration::from_secs(2);
pub const HISTORY: usize = 90;
const STALE_S: f64 = 15.0;
const SENSORS: [&str; 4] = ["Tctl", "Package id 0", "Tdie", "CPU"];
pub const PROFILES: [&str; 3] = ["quiet", "balanced", "cool"];

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Gpu {
    pub name: String,
    pub busy: u32,
    pub temp: Option<u32>,
    pub temp_limit: Option<u32>,
    pub watts: Option<u32>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub busy_history: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fans {
    pub profile: String,
    pub cpu_temp: f32,
    pub case_pct: u32,
    pub fan_rpm: BTreeMap<String, u32>,
    pub time: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Stats {
    pub cpu: u32,
    pub cpu_temp: Option<u32>,
    pub cpu_temp_limit: Option<u32>,
    pub cpu_sensor: Option<String>,
    pub memory_used: u64,
    pub memory_total: u64,
    pub gpus: Vec<Gpu>,
    pub fans: Option<Fans>,
    pub cpu_history: Vec<u32>,
    pub temp_history: Vec<u32>,
    pub memory_history: Vec<u32>,
    pub case_history: Vec<u32>,
}

impl Stats {
    pub fn memory_percent(&self) -> u32 {
        percent(self.memory_used, self.memory_total)
    }
}

pub fn percent(part: u64, whole: u64) -> u32 {
    if whole == 0 {
        return 0;
    }
    (part as f64 * 100.0 / whole as f64).round() as u32
}

pub fn push(history: &mut Vec<u32>, value: u32) {
    history.push(value);
    if history.len() > HISTORY {
        history.remove(0);
    }
}

pub fn pick_sensor<'a>(labels: impl Iterator<Item = &'a str> + Clone) -> Option<usize> {
    SENSORS
        .iter()
        .find_map(|wanted| labels.clone().position(|l| l.contains(wanted)))
}

pub fn stepped(profile: &str, by: i32) -> &'static str {
    let at = PROFILES.iter().position(|p| *p == profile).unwrap_or(0) as i32;
    PROFILES[(at + by).clamp(0, PROFILES.len() as i32 - 1) as usize]
}

pub fn read_fans(dir: &Path, now: f64) -> Option<Fans> {
    let text = std::fs::read_to_string(dir.join("status.json")).ok()?;
    match serde_json::from_str::<Fans>(&text) {
        Ok(fans) => (now - fans.time < STALE_S).then_some(fans),
        Err(e) => {
            log::debug!("fan status: {e}");
            None
        }
    }
}

pub fn set_profile(dir: &Path, profile: &str) -> Result<()> {
    anyhow::ensure!(
        PROFILES.contains(&profile),
        "no fan profile {profile}, there is {}",
        PROFILES.join(", ")
    );
    let path = dir.join("profile");
    std::fs::write(&path, format!("{profile}\n"))
        .with_context(|| format!("write {}", path.display()))
}

fn amd_cards(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut cards: Vec<_> = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.strip_prefix("card")
                .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
        })
        .map(|e| e.path().join("device"))
        .collect();
    cards.sort();
    cards
}

fn amd(path: PathBuf) -> Option<Gpu> {
    let card = GpuHandle::new_from_path(path).ok()?;
    if card.get_driver() != "amdgpu" {
        return None;
    }
    let monitor = card.hw_monitors.first();
    let temps = monitor.map(|m| m.get_temps()).unwrap_or_default();
    let edge = temps.get("edge").or_else(|| temps.values().next());
    let degrees = |t: f32| t.round() as u32;
    Some(Gpu {
        name: "AMD".into(),
        busy: u32::from(card.get_busy_percent().ok()?),
        temp: edge.and_then(|t| t.current).map(degrees),
        temp_limit: edge.and_then(|t| t.crit).map(degrees),
        watts: monitor
            .and_then(|m| m.get_power_average().or_else(|_| m.get_power_input()).ok())
            .map(|w| w.round() as u32),
        memory_used: card.get_used_vram().unwrap_or(0),
        memory_total: card.get_total_vram().unwrap_or(0),
        busy_history: Vec::new(),
    })
}

fn nvidia(nvml: &Nvml) -> Result<Vec<Gpu>> {
    (0..nvml.device_count()?)
        .map(|at| {
            let card = nvml.device_by_index(at)?;
            let memory = card.memory_info()?;
            let limit = [TemperatureThreshold::GpuMax, TemperatureThreshold::Slowdown]
                .into_iter()
                .find_map(|t| card.temperature_threshold(t).ok());
            Ok(Gpu {
                name: card.name()?,
                busy: card.utilization_rates()?.gpu,
                temp: card.temperature(TemperatureSensor::Gpu).ok(),
                temp_limit: limit,
                watts: card.power_usage().ok().map(|mw| mw / 1000),
                memory_used: memory.used,
                memory_total: memory.total,
                busy_history: Vec::new(),
            })
        })
        .collect()
}

pub struct Sampler {
    system: System,
    components: Components,
    nvml: Option<Nvml>,
    fans: PathBuf,
    last: Stats,
}

impl Sampler {
    pub fn new(fans: PathBuf) -> Result<Sampler> {
        let nvml = Nvml::init()
            .inspect_err(|e| log::info!("no NVIDIA readings: {e}"))
            .ok();
        let mut system = System::new().context("read the system")?;
        system.refresh_cpu_usage();
        std::thread::sleep(MINIMUM_CPU_UPDATE_INTERVAL);
        Ok(Sampler {
            system,
            components: Components::new_with_refreshed_list().context("read the sensors")?,
            nvml,
            fans,
            last: Stats::default(),
        })
    }

    pub fn read(&mut self) -> Result<Stats> {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.components.refresh(false);
        let mut next = std::mem::take(&mut self.last);
        next.cpu = self.system.global_cpu_usage().round() as u32;
        next.memory_total = self.system.total_memory();
        next.memory_used = next
            .memory_total
            .saturating_sub(self.system.available_memory());
        anyhow::ensure!(next.memory_total > 0, "the memory size could not be read");
        let sensor = pick_sensor(self.components.iter().map(|c| c.label()));
        let sensor = sensor.and_then(|at| self.components.get(at));
        next.cpu_sensor = sensor.map(|c| c.label().to_string());
        next.cpu_temp = sensor
            .and_then(|c| c.temperature())
            .map(|t| t.round() as u32);
        next.cpu_temp_limit = sensor.and_then(|c| c.critical()).map(|t| t.round() as u32);
        let mut gpus = match &self.nvml {
            Some(nvml) => nvidia(nvml).unwrap_or_else(|e| {
                log::debug!("NVIDIA: {e:#}");
                Vec::new()
            }),
            None => Vec::new(),
        };
        gpus.extend(
            amd_cards(Path::new("/sys/class/drm"))
                .into_iter()
                .filter_map(amd),
        );
        for (at, gpu) in gpus.iter_mut().enumerate() {
            gpu.busy_history = next
                .gpus
                .get(at)
                .map(|g| g.busy_history.clone())
                .unwrap_or_default();
            push(&mut gpu.busy_history, gpu.busy);
        }
        next.gpus = gpus;
        let now = jiff::Timestamp::now().as_millisecond() as f64 / 1000.0;
        next.fans = read_fans(&self.fans, now);
        if let Some(fans) = &next.fans {
            push(&mut next.case_history, fans.case_pct);
        }
        let memory = next.memory_percent();
        push(&mut next.cpu_history, next.cpu);
        push(&mut next.temp_history, next.cpu_temp.unwrap_or(0));
        push(&mut next.memory_history, memory);
        self.last = next.clone();
        Ok(next)
    }
}

pub fn watch(hub: Arc<Hub>, fans: PathBuf) {
    let mut sampler = match Sampler::new(fans) {
        Ok(sampler) => sampler,
        Err(e) => {
            log::error!("system readings: {e:#}");
            hub.update(|s| s.system = Reading::Failed(format!("{e:#}")));
            return;
        }
    };
    let mut first = true;
    loop {
        let next = Reading::of(sampler.read());
        if let Some(stats) = next.ready().filter(|_| first) {
            first = false;
            log::info!(
                "system: cpu sensor {:?}, {} GPUs, fan control {}",
                stats.cpu_sensor,
                stats.gpus.len(),
                stats.fans.is_some()
            );
        }
        hub.update(|s| s.system = next);
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cpu_sensor_is_picked_by_what_the_kernel_offers() {
        let pick = |l: &[&str]| pick_sensor(l.iter().copied());
        assert_eq!(pick(&["nvme Composite", "k10temp Tctl"]), Some(1));
        assert_eq!(pick(&["thinkpad CPU", "coretemp Package id 0"]), Some(1));
        assert_eq!(pick(&["thinkpad CPU"]), Some(0));
        assert_eq!(pick(&["nvme Composite"]), None);
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn fan_status_is_read_only_while_fresh_and_profiles_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_fans(dir.path(), 100.0), None);
        std::fs::write(
            dir.path().join("status.json"),
            r#"{"profile":"quiet","cpu_temp":51.5,"case_pct":30,"fan_rpm":{"a":700},"time":100,"gpus":[]}"#,
        )
        .unwrap();
        assert_eq!(read_fans(dir.path(), 101.0).unwrap().profile, "quiet");
        assert_eq!(read_fans(dir.path(), 200.0), None);
        set_profile(dir.path(), stepped("quiet", 1)).unwrap();
        let written = std::fs::read_to_string(dir.path().join("profile")).unwrap();
        assert_eq!(written, "balanced\n");
        assert_eq!(stepped("cool", 1), "cool");
        assert!(set_profile(dir.path(), "loud").is_err());
    }

    #[test]
    fn a_history_keeps_the_newest_samples() {
        let mut h = Vec::new();
        for n in 0..HISTORY as u32 + 3 {
            push(&mut h, n);
        }
        assert_eq!((h.len(), h[0]), (HISTORY, 3));
    }
}
