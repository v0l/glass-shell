use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, anyhow, bail};
use rusqlite::{Connection, OptionalExtension, params};
use rusqlite_migration::{M, Migrations};
use serde::{Deserialize, Serialize};

use crate::theme;

const SEEDED: &str = "seeded_from";

fn migrations() -> Migrations<'static> {
    Migrations::new(vec![M::up(
        "CREATE TABLE setting (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    )])
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub log: LogSettings,
    pub launcher: LauncherSettings,
    pub bar: BarSettings,
    pub osd: OsdSettings,
    pub notifications: NotificationSettings,
    pub auth: AuthSettings,
    pub lock: LockSettings,
    pub greeter: GreeterSettings,
    pub theme: toml::Table,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LogSettings {
    pub level: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BarSettings {
    pub height: u32,
    pub clock: String,
    pub volume_step: u32,
    pub volume_max: u32,
    pub network_editor: Vec<String>,
    pub lock: Vec<String>,
    pub system_monitor: Vec<String>,
    pub todo_file: String,
    pub fan_dir: String,
    pub mixer: Vec<String>,
    pub panel_width: u32,
    pub menu_width: u32,
    pub quick_width: u32,
    pub quick_zoom: u32,
    pub quick_position: QuickPosition,
    pub launcher: Vec<String>,
    pub stats: Vec<BarStat>,
    pub warn_load: u32,
    pub warn_memory: u32,
    pub warn_temp: u32,
    pub warn_temp_margin: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BarStat {
    GpuLoad,
    GpuTemp,
    GpuMemory,
    CpuLoad,
    CpuTemp,
    Fans,
    Memory,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickPosition {
    #[default]
    Item,
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    #[default]
    TopRight,
    TopLeft,
    TopCenter,
    BottomRight,
    BottomLeft,
    BottomCenter,
}

impl Position {
    pub const ALL: [Position; 6] = [
        Position::TopRight,
        Position::TopLeft,
        Position::TopCenter,
        Position::BottomRight,
        Position::BottomLeft,
        Position::BottomCenter,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Position::TopRight => "top-right",
            Position::TopLeft => "top-left",
            Position::TopCenter => "top-center",
            Position::BottomRight => "bottom-right",
            Position::BottomLeft => "bottom-left",
            Position::BottomCenter => "bottom-center",
        }
    }

    pub fn at_bottom(self) -> bool {
        matches!(
            self,
            Position::BottomRight | Position::BottomLeft | Position::BottomCenter
        )
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotificationSettings {
    pub position: Position,
    pub width: u32,
    pub max_shown: u32,
    pub history: u32,
    pub timeout_low: u32,
    pub timeout_normal: u32,
    pub timeout_critical: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LauncherSettings {
    pub width: u32,
    pub rows: u32,
    pub terminal: Vec<String>,
    pub pinned: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AuthSettings {
    pub width: u32,
}

impl Default for AuthSettings {
    fn default() -> AuthSettings {
        Settings::default().auth
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LockSettings {
    pub width: u32,
    pub clock: String,
    pub date: String,
    pub pam_service: String,
    pub fingerprint: bool,
    pub fingerprint_tries: u32,
}

impl Default for LockSettings {
    fn default() -> LockSettings {
        Settings::default().lock
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GreeterSettings {
    pub width: u32,
    pub clock: String,
    pub date: String,
    pub background: String,
    pub user: String,
    pub session: String,
}

impl Default for GreeterSettings {
    fn default() -> GreeterSettings {
        Settings::default().greeter
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OsdSettings {
    pub width: u32,
    pub margin: u32,
    pub timeout_ms: u32,
    pub backlight: String,
}

impl Default for OsdSettings {
    fn default() -> OsdSettings {
        Settings::default().osd
    }
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            log: LogSettings {
                level: "info".into(),
            },
            launcher: LauncherSettings {
                width: 320,
                rows: 8,
                terminal: Vec::new(),
                pinned: Vec::new(),
            },
            bar: BarSettings {
                height: 24,
                clock: "%a %-d %b  %H:%M".into(),
                launcher: vec!["launcher".into()],
                menu_width: 208,
                stats: vec![
                    BarStat::GpuLoad,
                    BarStat::GpuTemp,
                    BarStat::GpuMemory,
                    BarStat::CpuLoad,
                    BarStat::CpuTemp,
                    BarStat::Fans,
                    BarStat::Memory,
                ],
                warn_load: 90,
                warn_memory: 90,
                warn_temp: 85,
                warn_temp_margin: 10,
                volume_step: 2,
                volume_max: 150,
                network_editor: vec!["nm-connection-editor".into()],
                lock: vec![
                    "sh".into(),
                    "-c".into(),
                    "command -v hyprlock >/dev/null && exec hyprlock || exec swaylock -f".into(),
                ],
                system_monitor: vec!["alacritty".into(), "-e".into(), "btop".into()],
                todo_file: String::new(),
                fan_dir: "/run/desktop-fans".into(),
                mixer: vec!["pavucontrol".into()],
                panel_width: 340,
                quick_width: 380,
                quick_zoom: 140,
                quick_position: QuickPosition::Item,
            },
            osd: OsdSettings {
                width: 200,
                margin: 4,
                timeout_ms: 1500,
                backlight: String::new(),
            },
            notifications: NotificationSettings {
                position: Position::default(),
                width: 300,
                max_shown: 5,
                history: 100,
                timeout_low: 5,
                timeout_normal: 8,
                timeout_critical: 0,
            },
            auth: AuthSettings { width: 460 },
            lock: LockSettings {
                width: 320,
                clock: "%H:%M".into(),
                date: "%A %-d %B".into(),
                pam_service: String::new(),
                fingerprint: true,
                fingerprint_tries: 3,
            },
            greeter: GreeterSettings {
                width: 360,
                clock: "%H:%M".into(),
                date: "%A %-d %B".into(),
                background: String::new(),
                user: String::new(),
                session: String::new(),
            },
            theme: toml::Table::new(),
        }
    }
}

impl Default for LogSettings {
    fn default() -> LogSettings {
        Settings::default().log
    }
}

impl Default for BarSettings {
    fn default() -> BarSettings {
        Settings::default().bar
    }
}

impl Default for NotificationSettings {
    fn default() -> NotificationSettings {
        Settings::default().notifications
    }
}

impl Default for LauncherSettings {
    fn default() -> LauncherSettings {
        Settings::default().launcher
    }
}

impl Settings {
    pub fn parse(text: &str) -> Result<Settings> {
        let settings: Settings = toml::from_str(text)?;
        settings.check()?;
        Ok(settings)
    }

    fn check(&self) -> Result<()> {
        if self.launcher.width == 0 || self.launcher.rows == 0 {
            bail!("launcher.width and launcher.rows must be at least 1");
        }
        if self.auth.width == 0 {
            bail!("auth.width must be at least 1");
        }
        if self.osd.width == 0 || self.osd.timeout_ms == 0 {
            bail!("osd.width and osd.timeout_ms must be at least 1");
        }
        if self.notifications.width == 0 || self.notifications.max_shown == 0 {
            bail!("notifications.width and notifications.max_shown must be at least 1");
        }
        if self.lock.width == 0 || self.lock.fingerprint_tries == 0 {
            bail!("lock.width and lock.fingerprint_tries must be at least 1");
        }
        if self.greeter.width == 0 {
            bail!("greeter.width must be at least 1");
        }
        for (key, format) in [
            ("lock.clock", &self.lock.clock),
            ("lock.date", &self.lock.date),
            ("greeter.clock", &self.greeter.clock),
            ("greeter.date", &self.greeter.date),
        ] {
            jiff::fmt::strtime::format(format, &jiff::Zoned::now())
                .with_context(|| format!("{key} {format:?}"))?;
        }
        let bar = &self.bar;
        if [
            bar.height,
            bar.volume_step,
            bar.volume_max,
            bar.panel_width,
            bar.menu_width,
            bar.quick_width,
            bar.quick_zoom,
            bar.warn_load,
            bar.warn_memory,
            bar.warn_temp,
        ]
        .contains(&0)
        {
            bail!(
                "bar.height, volume_step, volume_max, panel_width, menu_width, quick_width, quick_zoom, warn_load, warn_memory and warn_temp must be at least 1"
            );
        }
        jiff::fmt::strtime::format(&self.bar.clock, &jiff::Zoned::now())
            .with_context(|| format!("bar.clock {:?}", self.bar.clock))?;
        self.log
            .level
            .parse::<log::LevelFilter>()
            .with_context(|| format!("log.level {:?}", self.log.level))?;
        theme::theme(&self.theme_text()?)?;
        Ok(())
    }

    pub fn theme_text(&self) -> Result<String> {
        Ok(toml::to_string(&self.theme)?)
    }

    fn table(&self) -> Result<toml::Table> {
        Ok(toml::Table::try_from(self)?)
    }

    pub fn keys() -> Vec<String> {
        flatten(&Settings::default().table().unwrap_or_default())
            .into_keys()
            .collect()
    }
}

fn flatten(table: &toml::Table) -> BTreeMap<String, toml::Value> {
    let mut out = BTreeMap::new();
    for (section, value) in table {
        match value {
            toml::Value::Table(t) if section != "theme" => {
                for (key, value) in t {
                    out.insert(format!("{section}.{key}"), value.clone());
                }
            }
            other => {
                out.insert(section.clone(), other.clone());
            }
        }
    }
    out
}

fn overlay(table: &mut toml::Table, key: &str, value: toml::Value) -> Result<()> {
    match key.split_once('.') {
        Some((section, name)) => {
            let t = table
                .get_mut(section)
                .and_then(toml::Value::as_table_mut)
                .ok_or_else(|| anyhow!("unknown setting {key}"))?;
            t.insert(name.into(), value);
        }
        None => {
            table.insert(key.into(), value);
        }
    }
    Ok(())
}

pub fn parse_value(text: &str) -> toml::Value {
    toml::from_str::<toml::Table>(&format!("v = {text}"))
        .ok()
        .and_then(|mut t| t.remove("v"))
        .unwrap_or_else(|| toml::Value::String(text.into()))
}

pub struct Store {
    db: Connection,
    pub seed_error: Option<String>,
    pub seeded_now: bool,
}

impl Store {
    pub fn open(path: &Path, seed: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        }
        let mut db = Connection::open(path).with_context(|| format!("open {}", path.display()))?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        migrations()
            .to_latest(&mut db)
            .with_context(|| format!("migrate {}", path.display()))?;
        let mut store = Store {
            db,
            seed_error: None,
            seeded_now: false,
        };
        if let Err(e) = store.seed(seed) {
            store.seed_error = Some(format!("config file {}: {e:#}", seed.display()));
        }
        Ok(store)
    }

    fn seed(&mut self, seed: &Path) -> Result<()> {
        let done: Option<String> = self
            .db
            .query_row("SELECT value FROM meta WHERE key = ?1", [SEEDED], |r| {
                r.get(0)
            })
            .optional()?;
        let stored: i64 = self
            .db
            .query_row("SELECT count(*) FROM setting", [], |r| r.get(0))?;
        if done.is_some() || stored > 0 || !seed.exists() {
            return Ok(());
        }
        self.import(&std::fs::read_to_string(seed)?)?;
        self.db.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            params![SEEDED, seed.display().to_string()],
        )?;
        self.seeded_now = true;
        Ok(())
    }

    fn stored(&self) -> Result<BTreeMap<String, toml::Value>> {
        let mut q = self.db.prepare("SELECT key, value FROM setting")?;
        let rows = q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        rows.map(|row| {
            let (key, value) = row?;
            let value = serde_json::from_str(&value).with_context(|| format!("stored {key}"))?;
            Ok((key, value))
        })
        .collect()
    }

    pub fn settings(&self) -> Result<Settings> {
        let mut table = Settings::default().table()?;
        for (key, value) in self.stored()? {
            overlay(&mut table, &key, value)?;
        }
        Ok(Settings::deserialize(table)?)
    }

    pub fn list(&self) -> Result<Vec<(String, toml::Value, bool)>> {
        let stored = self.stored()?;
        Ok(flatten(&self.settings()?.table()?)
            .into_iter()
            .map(|(k, v)| {
                let set = stored.contains_key(&k);
                (k, v, set)
            })
            .collect())
    }

    pub fn get(&self, key: &str) -> Result<toml::Value> {
        flatten(&self.settings()?.table()?)
            .remove(key)
            .ok_or_else(|| unknown(key))
    }

    pub fn set(&mut self, key: &str, value: toml::Value) -> Result<()> {
        self.write(&[(key.to_string(), value)])
    }

    pub fn unset(&mut self, key: &str) -> Result<()> {
        if !Settings::keys().iter().any(|k| k == key) {
            return Err(unknown(key));
        }
        self.db
            .execute("DELETE FROM setting WHERE key = ?1", [key])?;
        Ok(())
    }

    fn write(&mut self, values: &[(String, toml::Value)]) -> Result<()> {
        let keys = Settings::keys();
        let mut table = self.settings()?.table()?;
        for (key, value) in values {
            if !keys.contains(key) {
                return Err(unknown(key));
            }
            overlay(&mut table, key, value.clone())?;
        }
        let names: Vec<&str> = values.iter().map(|(k, _)| k.as_str()).collect();
        Settings::deserialize(table)
            .map_err(anyhow::Error::from)
            .and_then(|s| s.check())
            .with_context(|| format!("set {}", names.join(", ")))?;
        let tx = self.db.transaction()?;
        for (key, value) in values {
            tx.execute(
                "INSERT INTO setting (key, value) VALUES (?1, ?2)
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                params![key, serde_json::to_string(value)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn export(&self) -> Result<String> {
        Ok(toml::to_string(&self.settings()?)?)
    }

    pub fn import(&mut self, text: &str) -> Result<()> {
        Settings::parse(text)?;
        let table: toml::Table = toml::from_str(text)?;
        let values: Vec<_> = flatten(&table).into_iter().collect();
        self.write(&values)
    }
}

fn unknown(key: &str) -> anyhow::Error {
    anyhow!(
        "unknown setting {key}, the settings are {}",
        Settings::keys().join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sandbox() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn migrations_are_valid() {
        migrations().validate().unwrap();
    }

    #[test]
    fn no_file_and_no_store_gives_the_defaults() {
        let dir = sandbox();
        let store = Store::open(&dir.path().join("c.db"), &dir.path().join("none.toml")).unwrap();
        assert_eq!(store.settings().unwrap(), Settings::default());
        assert!(!store.seeded_now && store.seed_error.is_none());
    }

    #[test]
    fn the_file_seeds_an_empty_store_once() {
        let dir = sandbox();
        let (db, seed) = (dir.path().join("c.db"), dir.path().join("config.toml"));
        std::fs::write(&seed, "[launcher]\nrows = 3\n").unwrap();
        let store = Store::open(&db, &seed).unwrap();
        assert!(store.seeded_now);
        assert_eq!(store.settings().unwrap().launcher.rows, 3);
        std::fs::write(&seed, "[launcher]\nrows = 5\n").unwrap();
        let store = Store::open(&db, &seed).unwrap();
        assert!(!store.seeded_now);
        assert_eq!(store.settings().unwrap().launcher.rows, 3);
        assert!(seed.exists());
    }

    #[test]
    fn a_bad_file_names_its_key_and_is_read_again_once_fixed() {
        let dir = sandbox();
        let (db, seed) = (dir.path().join("c.db"), dir.path().join("config.toml"));
        std::fs::write(&seed, "[launcher]\nrowz = 3\n").unwrap();
        let store = Store::open(&db, &seed).unwrap();
        assert!(store.seed_error.as_deref().unwrap().contains("rowz"));
        assert_eq!(store.settings().unwrap(), Settings::default());
        std::fs::write(&seed, "[launcher]\nrows = 3\n").unwrap();
        let store = Store::open(&db, &seed).unwrap();
        assert_eq!(store.settings().unwrap().launcher.rows, 3);
    }

    #[test]
    fn set_get_unset_export_and_import_round_trip() {
        let dir = sandbox();
        let none = dir.path().join("none");
        let mut store = Store::open(&dir.path().join("c.db"), &none).unwrap();
        store.set("launcher.rows", parse_value("12")).unwrap();
        store
            .set("launcher.terminal", parse_value(r#"["foot", "-e"]"#))
            .unwrap();
        store.set("log.level", parse_value("debug")).unwrap();
        store
            .set(
                "theme",
                parse_value(r##"{ colors = { accent = "#ff0000" } }"##),
            )
            .unwrap();
        assert_eq!(
            store.get("launcher.rows").unwrap(),
            toml::Value::Integer(12)
        );
        let text = store.export().unwrap();
        let mut other = Store::open(&dir.path().join("d.db"), &none).unwrap();
        other.import(&text).unwrap();
        assert_eq!(other.settings().unwrap(), store.settings().unwrap());
        store.unset("launcher.rows").unwrap();
        assert_eq!(store.settings().unwrap().launcher.rows, 8);
    }

    #[test]
    fn every_notification_position_is_read_from_the_file_and_the_store() {
        let dir = sandbox();
        let mut store = Store::open(&dir.path().join("c.db"), &dir.path().join("none")).unwrap();
        assert_eq!(
            store.settings().unwrap().notifications.position,
            Position::TopRight
        );
        for position in Position::ALL {
            let name = position.name();
            let file = format!("[notifications]\nposition = \"{name}\"\n");
            let read = Settings::parse(&file).unwrap();
            assert_eq!(read.notifications.position, position);
            store
                .set("notifications.position", parse_value(name))
                .unwrap();
            assert_eq!(store.settings().unwrap().notifications.position, position);
            assert!(
                store
                    .export()
                    .unwrap()
                    .contains(&format!("position = \"{name}\""))
            );
        }
        let refused = Settings::parse("[notifications]\nposition = \"middle\"\n").unwrap_err();
        let refused = format!("{refused:#}");
        let listed = refused.split("expected one of ").nth(1).unwrap();
        assert_eq!(listed.matches('`').count() / 2, Position::ALL.len());
        for position in Position::ALL {
            assert!(listed.contains(position.name()), "{listed}");
        }
    }

    #[test]
    fn every_key_refuses_a_value_of_the_wrong_kind() {
        let dir = sandbox();
        let mut store = Store::open(&dir.path().join("c.db"), &dir.path().join("none")).unwrap();
        for key in Settings::keys() {
            assert!(
                store
                    .set(&key, toml::Value::Array(vec![toml::Value::Boolean(true)]))
                    .is_err(),
                "{key}"
            );
        }
        for (key, value) in [
            ("launcher.rows", "0"),
            ("launcher.width", "0"),
            ("auth.width", "0"),
            ("osd.width", "0"),
            ("osd.timeout_ms", "0"),
            ("bar.height", "0"),
            ("bar.menu_width", "0"),
            ("bar.clock", "%!"),
            ("bar.stats", "[\"disk\"]"),
            ("bar.warn_load", "0"),
            ("bar.warn_memory", "0"),
            ("bar.warn_temp", "0"),
            ("bar.warn_temp_margin", "-1"),
            ("lock.width", "0"),
            ("lock.clock", "%!"),
            ("lock.fingerprint_tries", "0"),
            ("notifications.width", "0"),
            ("notifications.max_shown", "0"),
            ("notifications.position", "middle"),
            ("log.level", "loud"),
            ("theme", "{ nonsense = 1 }"),
            ("launcher.nothing", "1"),
        ] {
            assert!(store.set(key, parse_value(value)).is_err(), "{key}={value}");
        }
        assert_eq!(store.settings().unwrap(), Settings::default());
    }
}
