use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::channel;

use anyhow::{Context, Result};
use glass_shell::config::BarSettings;
use notify::{RecursiveMode, Watcher};
use serde::Serialize;

use crate::state::{Hub, Reading};

const DONE: &str = "x ";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Item {
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Add(String),
    Toggle(usize),
    Remove(usize),
    ClearDone,
}

pub fn parse(text: &str) -> Vec<Item> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| match l.strip_prefix(DONE) {
            Some(rest) => Item {
                text: rest.into(),
                done: true,
            },
            None => Item {
                text: l.into(),
                done: false,
            },
        })
        .collect()
}

pub fn format(items: &[Item]) -> String {
    items
        .iter()
        .map(|i| format!("{}{}\n", if i.done { DONE } else { "" }, i.text))
        .collect()
}

pub fn apply(items: &mut Vec<Item>, change: &Change) {
    match change {
        Change::Add(text) => {
            let text = text.trim().replace('\n', " ");
            if !text.is_empty() {
                items.push(Item { text, done: false });
            }
        }
        Change::Toggle(at) => {
            if let Some(item) = items.get_mut(*at) {
                item.done = !item.done;
            }
        }
        Change::Remove(at) => {
            if *at < items.len() {
                items.remove(*at);
            }
        }
        Change::ClearDone => items.retain(|i| !i.done),
    }
}

pub fn path(settings: &BarSettings) -> Result<PathBuf> {
    if !settings.todo_file.is_empty() {
        return Ok(PathBuf::from(&settings.todo_file));
    }
    xdg::BaseDirectories::new()
        .get_data_home()
        .map(|d| d.join("todo.txt"))
        .context("no data home, set HOME")
}

pub fn read(path: &Path) -> Result<Vec<Item>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(parse(&text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

pub fn change(path: &Path, change: &Change) -> Result<()> {
    let mut items = read(path)?;
    apply(&mut items, change);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    }
    std::fs::write(path, format(&items)).with_context(|| format!("write {}", path.display()))
}

pub fn publish(hub: &Hub, path: &Path) {
    let next = Reading::of(read(path));
    hub.update(|s| s.todo = next);
}

pub fn watch(hub: Arc<Hub>, path: PathBuf) {
    if let Err(e) = follow(&hub, &path) {
        log::error!("watch the todo list: {e:#}");
        publish(&hub, &path);
    }
}

fn follow(hub: &Hub, path: &Path) -> Result<()> {
    let dir = path.parent().context("the todo file has no folder")?;
    std::fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    let (send, receive) = channel();
    let mut watcher = notify::recommended_watcher(send).context("start the file watcher")?;
    watcher
        .watch(dir, RecursiveMode::NonRecursive)
        .with_context(|| format!("watch {}", dir.display()))?;
    publish(hub, path);
    for event in receive {
        let event = event.context("watch the todo file")?;
        let ours = event
            .paths
            .iter()
            .any(|p| p.file_name() == path.file_name());
        if ours && !event.kind.is_access() {
            publish(hub, path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quickshell_file_is_read_changed_and_written_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/todo.txt");
        assert_eq!(read(&path).unwrap(), Vec::new());
        for step in [
            Change::Add("  milk ".into()),
            Change::Add("bread".into()),
            Change::Add("   ".into()),
            Change::Toggle(0),
            Change::Toggle(9),
        ] {
            change(&path, &step).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x milk\nbread\n");
        change(&path, &Change::ClearDone).unwrap();
        change(&path, &Change::Remove(4)).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "bread\n");
        change(&path, &Change::Remove(0)).unwrap();
        assert_eq!(read(&path).unwrap(), Vec::new());
    }
}
