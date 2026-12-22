//! スマホとのインターフェース。違うのが手順そのものなら、ここに実装を追加する。

pub mod adb;
pub mod android;
pub mod hub;

use crate::line::machine::{NetId, PhoneCommand, PhoneEvent};
use crate::line::tuner::Method;
use crate::relay::{Family, OpenError, Target, Tunnel};
use serde::Deserialize;
use std::future::Future;
use std::pin::Pin;
use tokio::sync::mpsc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// スマホの中で SIM を区別する番号(Android の subscription ID)。
pub type SimId = u32;

/// スマホに保存されている SIM。有効でない eSIM も含む。
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Sim {
    pub id: SimId,
    pub name: String,
    /// 通信会社の番号。同じなら、IP の変え方の記録を引き継ぐ。
    pub carrier: i64,
    pub embedded: bool,
    pub active: bool,
}

/// スマホからの通知。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// 使えるようになった。`cut` は切れたままの方法、`data_sim` は今のデータ用の SIM。
    Up { cut: Vec<Method>, sims: Vec<Sim>, data_sim: Option<SimId> },
    Down { reason: String },
    /// モバイル回線を得た。`sim` はその回線の SIM。分からなければ None。
    NetUp { net: NetId, sim: Option<SimId> },
    /// 使っている SIM の回線へ、そのまま渡す通知。
    Line(PhoneEvent),
}

/// スマホへの指示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Line(PhoneCommand),
    /// この SIM をデータ用にする。有効でない eSIM なら、先に有効にする。
    Select(SimId),
}

pub trait Phone: Send + Sync + 'static {
    /// 状態を知らせ続け、指示に従う。`signals` の受け手がいなくなるまで戻らない。
    /// 使えなくなったら `Down`、使えるようになったら `Up` を送る。`Up` と `Up` の間には必ず `Down` が入る。
    fn run<'a>(&'a self, orders: mpsc::Receiver<Order>, signals: mpsc::Sender<Signal>) -> BoxFuture<'a, ()>;

    /// モバイル回線で宛先へつなぐ。モバイル回線が無ければ拒否する。ほかの経路は決して使わない。
    fn open<'a>(&'a self, target: &'a Target, families: &'a [Family]) -> BoxFuture<'a, Result<Tunnel, OpenError>>;
}
