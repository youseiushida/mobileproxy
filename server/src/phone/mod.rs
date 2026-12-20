//! スマホとのインターフェース。違うのが手順そのものなら、ここに実装を追加する。

pub mod adb;
pub mod android;

use crate::line::machine::{PhoneCommand, PhoneEvent};
use crate::relay::{Family, OpenError, Target, Tunnel};
use std::future::Future;
use std::pin::Pin;
use tokio::sync::mpsc;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

pub trait Phone: Send + Sync + 'static {
    /// 状態を知らせ続け、指示に従う。`events` の受け手がいなくなるまで戻らない。
    /// 使えなくなったら `Down`、使えるようになったら `Up` を送る。`Up` と `Up` の間には必ず `Down` が入る。
    fn run<'a>(&'a self, commands: mpsc::Receiver<PhoneCommand>, events: mpsc::Sender<PhoneEvent>) -> BoxFuture<'a, ()>;

    /// モバイル回線で宛先へつなぐ。モバイル回線が無ければ拒否する。ほかの経路は決して使わない。
    fn open<'a>(&'a self, target: &'a Target, families: &'a [Family]) -> BoxFuture<'a, Result<Tunnel, OpenError>>;
}
