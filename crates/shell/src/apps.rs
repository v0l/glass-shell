use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;

use freedesktop_desktop_entry::{DesktopEntry, Iter, default_paths};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct App {
    pub id: String,
    pub name: String,
    pub generic: String,
    pub keywords: Vec<String>,
    pub exec: Vec<String>,
    pub terminal: bool,
    pub icon: Option<String>,
    pub dir: Option<PathBuf>,
    pub file: PathBuf,
    pub desktop_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Skipped {
    pub file: PathBuf,
    pub why: String,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub apps: Vec<App>,
    pub skipped: Vec<Skipped>,
}

impl Catalog {
    pub fn find(&self, id: &str) -> Option<&App> {
        let id = id.strip_suffix(".desktop").unwrap_or(id);
        self.apps.iter().find(|a| a.id == id)
    }
}

#[derive(Clone, Debug)]
pub struct Env {
    pub dirs: Vec<PathBuf>,
    pub locales: Vec<String>,
    pub desktops: Vec<String>,
    pub path: OsString,
}

impl Env {
    pub fn read() -> Env {
        let var = |name: &str| std::env::var(name).unwrap_or_default();
        let messages = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .map(|n| var(n))
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        Env {
            dirs: default_paths().collect(),
            locales: locales(&var("LANGUAGE"), &messages),
            desktops: list(&var("XDG_CURRENT_DESKTOP"), ':'),
            path: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    pub fn program(&self, name: &str) -> Option<PathBuf> {
        which::which_in(name, Some(&self.path), "/").ok()
    }
}

fn list(value: &str, separator: char) -> Vec<String> {
    value
        .split(separator)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn locales(language: &str, messages: &str) -> Vec<String> {
    let mut out = list(language, ':');
    let (name, modifier) = match messages.split_once('@') {
        Some((n, m)) => (n, Some(m)),
        None => (messages, None),
    };
    let name = name.split('.').next().unwrap_or_default();
    if !name.is_empty() && name != "C" && name != "POSIX" {
        if let Some(m) = modifier {
            out.push(format!("{name}@{m}"));
        }
        out.push(name.into());
    }
    out
}

pub fn scan(env: &Env) -> Catalog {
    let mut catalog = Catalog::default();
    let mut seen = HashSet::new();
    for file in Iter::new(env.dirs.clone().into_iter()) {
        let entry = match DesktopEntry::from_path(file.clone(), Some(&env.locales)) {
            Ok(e) => e,
            Err(e) => {
                catalog.skipped.push(Skipped {
                    file,
                    why: format!("unreadable: {e}"),
                });
                continue;
            }
        };
        if !seen.insert(entry.id().to_string()) {
            catalog.skipped.push(Skipped {
                file,
                why: "an earlier directory has the same id".into(),
            });
            continue;
        }
        match app(&entry, env) {
            Ok(app) => catalog.apps.push(app),
            Err(why) => catalog.skipped.push(Skipped { file, why }),
        }
    }
    catalog
        .apps
        .sort_by_cached_key(|a| (a.name.to_lowercase(), a.id.clone()));
    catalog
}

fn app(entry: &DesktopEntry, env: &Env) -> Result<App, String> {
    if entry.type_() != Some("Application") {
        return Err("not an application".into());
    }
    if entry.hidden() {
        return Err("Hidden".into());
    }
    if entry.no_display() {
        return Err("NoDisplay".into());
    }
    let named = |wanted: &[&str]| {
        wanted
            .iter()
            .any(|w| env.desktops.iter().any(|d| d.eq_ignore_ascii_case(w)))
    };
    if entry.only_show_in().is_some_and(|w| !named(&w)) {
        return Err("OnlyShowIn leaves out this desktop".into());
    }
    if entry.not_show_in().is_some_and(|w| named(&w)) {
        return Err("NotShowIn names this desktop".into());
    }
    if let Some(t) = entry.try_exec()
        && env.program(t).is_none()
    {
        return Err(format!("TryExec {t} is not installed"));
    }
    let locales = &env.locales;
    let name = entry.name(locales).ok_or("no Name")?.into_owned();
    let exec = entry
        .parse_exec_with_uris(&[], locales)
        .map_err(|e| format!("Exec: {e}"))?;
    Ok(App {
        id: entry.id().to_string(),
        name,
        generic: entry
            .generic_name(locales)
            .map(|g| g.into_owned())
            .unwrap_or_default(),
        keywords: entry
            .keywords(locales)
            .unwrap_or_default()
            .into_iter()
            .filter(|k| !k.is_empty())
            .map(|k| k.into_owned())
            .collect(),
        exec,
        terminal: entry.terminal(),
        icon: entry.icon().map(String::from),
        desktop_names: list(entry.desktop_entry("DesktopNames").unwrap_or_default(), ';'),
        dir: entry.path().filter(|p| !p.is_empty()).map(PathBuf::from),
        file: entry.path.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &std::path::Path, name: &str, body: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), format!("[Desktop Entry]\n{body}")).unwrap();
    }

    #[test]
    fn only_entries_a_person_can_launch_are_listed() {
        let root = tempfile::tempdir().unwrap();
        let (mine, system) = (
            root.path().join("mine/applications"),
            root.path().join("system/applications"),
        );
        let ok = "Type=Application\nExec=true %U\n";
        write(
            &system,
            "good.desktop",
            &format!("{ok}Name=Good\nName[de]=Gut\nGenericName=Thing\nKeywords=a;b;\n"),
        );
        write(
            &system,
            "hidden.desktop",
            &format!("{ok}Name=H\nHidden=true\n"),
        );
        write(
            &system,
            "quiet.desktop",
            &format!("{ok}Name=Q\nNoDisplay=true\n"),
        );
        write(
            &system,
            "gnome.desktop",
            &format!("{ok}Name=G\nOnlyShowIn=GNOME;\n"),
        );
        write(
            &system,
            "nothypr.desktop",
            &format!("{ok}Name=N\nNotShowIn=Hyprland;\n"),
        );
        write(
            &system,
            "gone.desktop",
            &format!("{ok}Name=T\nTryExec=no-such-program\n"),
        );
        write(&system, "link.desktop", "Type=Link\nName=L\nURL=x\n");
        write(
            &system,
            "shadow.desktop",
            &format!("{ok}Name=System copy\n"),
        );
        write(
            &mine,
            "shadow.desktop",
            &format!("{ok}Name=Shadowed\nHidden=true\n"),
        );
        let env = Env {
            dirs: vec![mine, system],
            locales: locales("", "de_DE.UTF-8"),
            desktops: vec!["hyprland".into()],
            path: std::env::var_os("PATH").unwrap(),
        };
        let found = scan(&env);
        let ids: Vec<_> = found.apps.iter().map(|a| a.id.as_str()).collect();
        assert_eq!(ids, ["good"]);
        let good = found.find("good.desktop").unwrap();
        assert_eq!(
            (good.name.as_str(), good.exec.as_slice()),
            ("Gut", &["true".to_string()][..])
        );
        assert_eq!(good.keywords, ["a", "b"]);
        assert_eq!(found.skipped.len(), 8, "{:?}", found.skipped);
    }

    #[test]
    fn locales_follow_language_then_the_message_locale() {
        assert_eq!(locales("ga:en", "en_IE.UTF-8"), ["ga", "en", "en_IE"]);
        assert_eq!(locales("", "sr_RS.UTF-8@latin"), ["sr_RS@latin", "sr_RS"]);
        assert!(locales("", "C.UTF-8").is_empty());
    }
}
