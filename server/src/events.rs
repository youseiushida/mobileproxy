//! 外部へ通知するイベント。決めた件数だけメモリに残し、番号で続きから読める。

use crate::clock;
use crate::line::machine::Record;
use serde::Serialize;
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::sync::watch;

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub id: u64,
    pub at_ms: u64,
    pub line: String,
    #[serde(flatten)]
    pub record: Record,
}

#[derive(Debug, Serialize)]
pub struct Page {
    /// `after` より後の一部が、もう残っていない。現在の状態は `GET /lines` で再取得する。
    pub truncated: bool,
    pub events: Vec<Entry>,
}

pub struct EventLog {
    capacity: usize,
    first: u64,
    entries: Mutex<VecDeque<Entry>>,
    last: watch::Sender<u64>,
}

impl EventLog {
    /// 番号は起動した時刻から始める。再起動しても前の番号より大きくなり、途切れたことも分かる。
    pub fn new(capacity: usize, started_ms: u64) -> Self {
        let first = started_ms * 1000;
        Self { capacity, first, entries: Mutex::new(VecDeque::new()), last: watch::Sender::new(first) }
    }

    pub fn push(&self, line: &str, record: Record) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let id = *self.last.borrow() + 1;
        if entries.len() == self.capacity {
            entries.pop_front();
        }
        entries.push_back(Entry { id, at_ms: clock::unix_ms(), line: line.into(), record });
        self.last.send_replace(id);
    }

    /// `after` を省くと、残っているものをすべて返す。
    pub fn after(&self, after: Option<u64>) -> Page {
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let oldest = entries.front().map_or(self.first + 1, |e| e.id);
        Page {
            truncated: after.is_some_and(|n| n.saturating_add(1) < oldest),
            events: entries.iter().filter(|e| after.is_none_or(|n| e.id > n)).cloned().collect(),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.last.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 続きから読め_古すぎれば分かる() {
        let log = EventLog::new(2, 1);
        (0..3).for_each(|i| log.push("a", Record::RotationStarted { operation: i }));
        let read = |after| {
            let page = log.after(after);
            (page.events.iter().map(|e| e.id).collect::<Vec<_>>(), page.truncated)
        };
        assert_eq!(read(None), (vec![1002, 1003], false));
        assert_eq!(read(Some(1001)), (vec![1002, 1003], false));
        assert_eq!(read(Some(1002)), (vec![1003], false));
        assert_eq!(read(Some(1000)), (vec![1002, 1003], true));
        assert!(EventLog::new(2, 2).after(Some(1003)).truncated, "再起動の前の番号");
    }
}
