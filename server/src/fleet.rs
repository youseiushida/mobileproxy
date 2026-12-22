//! このサーバーにつながった回線の全体。

use crate::line::actor::{LineHandle, View};
use crate::line::machine::{ActivateReply, RotateReply};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::Mutex;

pub struct Fleet {
    lines: BTreeMap<String, LineHandle>,
    min_ready: usize,
    operations: AtomicU64,
    /// 「残りの数を数えて、受け付ける」を 1 つずつ行う。
    gate: Mutex<()>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotate {
    Reply(RotateReply),
    /// 受け付けると、使える回線が `min_ready` を下回る。
    TooFewReady,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activate {
    Reply(ActivateReply),
    /// 受け付けると、使える回線が `min_ready` を下回る。
    TooFewReady,
    /// 同じスマホの別の回線が、IP の変更か切り替えの途中。
    PhoneBusy,
}

impl Fleet {
    pub fn new(lines: BTreeMap<String, LineHandle>, min_ready: usize, started_ms: u64) -> Self {
        Self { lines, min_ready, operations: AtomicU64::new(started_ms * 1000), gate: Mutex::new(()) }
    }

    pub fn line(&self, id: &str) -> Option<&LineHandle> {
        self.lines.get(id)
    }

    pub fn views(&self) -> Vec<View> {
        self.lines.values().map(LineHandle::view).collect()
    }

    pub async fn rotate(&self, id: &str) -> Option<Rotate> {
        let line = self.lines.get(id)?;
        let _gate = self.gate.lock().await;
        let others = self.lines.iter().filter(|(other, l)| *other != id && l.view().ready()).count();
        if line.view().ready() && others < self.min_ready {
            return Some(Rotate::TooFewReady);
        }
        let operation = self.operations.fetch_add(1, Ordering::Relaxed) + 1;
        Some(Rotate::Reply(line.rotate(operation).await))
    }

    /// 同じスマホの回線のうち、この回線を使うようにする。今使っている回線は待機になる。
    pub async fn activate(&self, id: &str) -> Option<Activate> {
        let line = self.lines.get(id)?;
        let _gate = self.gate.lock().await;
        let phone = line.view().phone;
        let views = self.views();
        let (siblings, others): (Vec<_>, Vec<_>) = views.iter().filter(|v| v.id != id).partition(|v| v.phone == phone);
        if siblings.iter().any(|v| v.operation.is_some()) {
            return Some(Activate::PhoneBusy);
        }
        if siblings.iter().any(|v| v.ready()) && others.iter().filter(|v| v.ready()).count() < self.min_ready {
            return Some(Activate::TooFewReady);
        }
        let operation = self.operations.fetch_add(1, Ordering::Relaxed) + 1;
        Some(Activate::Reply(line.activate(operation).await))
    }
}
