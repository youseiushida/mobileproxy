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

pub struct Store {
    path: PathBuf,
    lines: Mutex<BTreeMap<String, Saved>>,
}

impl Store {
    pub fn load(path: &Path) -> io::Result<Self> {
        let wrong = |e: &dyn std::fmt::Display| io::Error::other(format!("{}: {e}", path.display()));
        let lines = match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| wrong(&e))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(e) => return Err(wrong(&e)),
        };
        Ok(Self { path: path.into(), lines: Mutex::new(lines) })
    }

    pub fn get(&self, line: &str) -> Saved {
        self.lines.lock().unwrap_or_else(|e| e.into_inner()).get(line).cloned().unwrap_or_default()
    }

    /// 書きかけのファイルを残さないように、別名で書いてから置き換える。
    pub fn set(&self, line: &str, saved: Saved) -> io::Result<()> {
        let mut lines = self.lines.lock().unwrap_or_else(|e| e.into_inner());
        lines.insert(line.into(), saved);
        let mut name = self.path.clone().into_os_string();
        name.push(".new");
        let mut file = std::fs::File::create(&name)?;
        file.write_all(&serde_json::to_vec_pretty(&*lines)?)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&name, &self.path)
    }
}
