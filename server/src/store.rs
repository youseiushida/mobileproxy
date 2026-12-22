//! 再起動しても残す記録。設定とは別のファイルに置く。

use crate::line::tuner::Tuning;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    pub enabled: bool,
    pub tuning: Tuning,
}

impl Default for Saved {
    fn default() -> Self {
        Self { enabled: true, tuning: Tuning::default() }
    }
}

/// ファイルの内容。
#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    lines: BTreeMap<String, Saved>,
    /// スマホごとの、使う回線。
    selected: BTreeMap<String, String>,
}

pub struct Store {
    path: PathBuf,
    content: Mutex<Content>,
}

impl Store {
    pub fn load(path: &Path) -> io::Result<Self> {
        let wrong = |e: &dyn std::fmt::Display| io::Error::other(format!("{}: {e}", path.display()));
        let content = match std::fs::read(path) {
            // 「使う回線」を持たない、前の形式も読む
            Ok(bytes) => match serde_json::from_slice::<BTreeMap<String, Saved>>(&bytes) {
                Ok(lines) => Content { lines, selected: BTreeMap::new() },
                Err(_) => serde_json::from_slice(&bytes).map_err(|e| wrong(&e))?,
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Content::default(),
            Err(e) => return Err(wrong(&e)),
        };
        Ok(Self { path: path.into(), content: Mutex::new(content) })
    }

    pub fn get(&self, line: &str) -> Saved {
        self.content.lock().unwrap_or_else(|e| e.into_inner()).lines.get(line).cloned().unwrap_or_default()
    }

    pub fn selected(&self, phone: &str) -> Option<String> {
        self.content.lock().unwrap_or_else(|e| e.into_inner()).selected.get(phone).cloned()
    }

    pub fn set(&self, line: &str, saved: Saved) -> io::Result<()> {
        self.write(|content| drop(content.lines.insert(line.into(), saved)))
    }

    pub fn select(&self, phone: &str, line: String) -> io::Result<()> {
        self.write(|content| drop(content.selected.insert(phone.into(), line)))
    }

    /// 書きかけのファイルを残さないように、別名で書いてから置き換える。
    fn write(&self, change: impl FnOnce(&mut Content)) -> io::Result<()> {
        let mut content = self.content.lock().unwrap_or_else(|e| e.into_inner());
        change(&mut content);
        let mut name = self.path.clone().into_os_string();
        name.push(".new");
        let mut file = std::fs::File::create(&name)?;
        file.write_all(&serde_json::to_vec_pretty(&*content)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&name, &self.path)
    }
}
