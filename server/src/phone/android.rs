//! Android の実装。adb で agent を送り、shell 権限で動かす。アプリのインストールは不要。

use super::adb::{Adb, Devices};
use super::{BoxFuture, Order, Phone, Signal, Sim, SimId};
use crate::clock;
use crate::line::machine::{NetId, PhoneCommand, PhoneEvent};
use crate::line::tuner::Method;
use crate::log;
use crate::relay::{Family, OpenError, Target, Tunnel};
use serde::Deserialize;
use serde_json::json;
use std::io;
use std::sync::Arc;
use std::sync::RwLock;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, watch};

const PROTOCOL: u32 = 2;
pub const REMOTE: &str = "/data/local/tmp/mproxy-agent.jar";
/// agent の 1 行の長さの上限。
const LINE_LIMIT: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Report {
    Hello { protocol: u32, cut: Vec<Method>, sims: Vec<Sim>, data_sim: Option<SimId> },
    NetUp { net: NetId, sim: Option<SimId> },
    NetDown { net: NetId },
    NetChanged { net: NetId },
    RadioOff,
    RadioOn,
    CommandFailed { message: String },
    Log { message: String },
}

pub struct Android {
    pub name: String,
    pub serial: String,
    pub adb: Adb,
    pub devices: watch::Receiver<Devices>,
    pub agent: Arc<[u8]>,
    /// agent が準備完了を報告するまでの期限。
    pub start: Duration,
    /// agent が終わった後、起動し直すまでの間隔。
    pub retry: Duration,
    /// 動いている agent が待ち受けている名前。
    socket: RwLock<Option<String>>,
}

impl Android {
    pub fn new(name: String, serial: String, adb: Adb, devices: watch::Receiver<Devices>, agent: Arc<[u8]>, start: Duration, retry: Duration) -> Self {
        Self { name, serial, adb, devices, agent, start, retry, socket: RwLock::new(None) }
    }

    async fn supervise(&self, mut commands: mpsc::Receiver<Order>, events: mpsc::Sender<Signal>) {
        let mut devices = self.devices.clone();
        loop {
            let state = devices.borrow_and_update().get(&self.serial).cloned();
            if state.as_deref() != Some("device") {
                let reason = format!("usb_{}", state.as_deref().unwrap_or("absent"));
                if events.send(Signal::Down { reason }).await.is_err() || devices.changed().await.is_err() {
                    return;
                }
                continue;
            }
            let ended = tokio::select! {
                r = self.session(&mut commands, &events) => r.unwrap_or_else(|e| e.to_string()),
                _ = devices.wait_for(|d| d.get(&self.serial).map(String::as_str) != Some("device")) => "usb_lost".into(),
                _ = events.closed() => return,
            };
            self.set_socket(None);
            log(&format!("{}: agent ended: {ended}", self.name));
            if events.send(Signal::Down { reason: "agent_ended".into() }).await.is_err() {
                return;
            }
            clock::sleep(self.retry).await;
        }
    }

    fn set_socket(&self, name: Option<String>) {
        *self.socket.write().unwrap_or_else(|e| e.into_inner()) = name;
    }

    /// agent を 1 回動かす。戻り値は終わった理由。
    async fn session(&self, commands: &mut mpsc::Receiver<Order>, events: &mpsc::Sender<Signal>) -> io::Result<String> {
        self.adb.push(&self.serial, &self.agent, REMOTE).await?;
        // 前の agent が終わりかけていてもぶつからないように、毎回違う名前にする
        let socket = format!("mproxy-{}-{}", std::process::id(), clock::unix_ms());
        // 接続が切れると、OS は HUP(adb の exec: は疑似端末なので)と PIPE(報告を書こうとしたとき)で agent を終わらせる。
        // どちらも無視させ、入力の終わりに自分で気づいて、切った回線を復帰させてから終わるようにする
        let command = format!("exec:trap '' HUP PIPE; CLASSPATH={REMOTE} exec app_process / mproxy.MainKt {socket} 2>&1");
        let (read, mut write) = self.adb.service(&self.serial, &command).await?.into_split();
        let mut read = BufReader::new(read);
        while commands.try_recv().is_ok() {} // 前の agent への指示は捨てる

        let hello = clock::within(self.start, async {
            loop {
                match self.next(&mut read).await? {
                    Some(Report::Hello { protocol: PROTOCOL, cut, sims, data_sim }) => return Ok(Signal::Up { cut, sims, data_sim }),
                    Some(Report::Hello { protocol, .. }) => return Err(io::Error::other(format!("protocol {protocol} != {PROTOCOL}"))),
                    Some(Report::Log { message }) => log(&format!("{}: {message}", self.name)),
                    Some(_) => {}
                    None => return Err(io::Error::other("ended before hello")),
                }
            }
        });
        let up = hello.await.unwrap_or_else(|_| Err(io::Error::other("no hello within deadlines.agent_start")))?;
        self.set_socket(Some(socket));
        let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
        events.send(up).await.map_err(|_| gone())?;

        let mut lines = std::pin::pin!(async {
            while let Some(report) = self.next(&mut read).await? {
                let event = match report {
                    Report::NetUp { net, sim } => Signal::NetUp { net, sim },
                    Report::NetDown { net } => Signal::Line(PhoneEvent::NetDown(net)),
                    Report::NetChanged { net } => Signal::Line(PhoneEvent::NetChanged(net)),
                    Report::RadioOff => Signal::Line(PhoneEvent::RadioOff),
                    Report::RadioOn => Signal::Line(PhoneEvent::RadioOn),
                    Report::CommandFailed { message } => Signal::Line(PhoneEvent::CommandFailed { message }),
                    Report::Log { message } => {
                        log(&format!("{}: {message}", self.name));
                        continue;
                    }
                    Report::Hello { .. } => return Err(io::Error::other("second hello")),
                };
                events.send(event).await.map_err(|_| gone())?;
            }
            io::Result::Ok("closed".to_string())
        });
        loop {
            tokio::select! {
                end = &mut lines => return end,
                command = commands.recv() => {
                    let line = match command {
                        Some(Order::Line(PhoneCommand::Cut { method, limit })) => json!({ "c": "cut", "method": method, "limit_ms": limit.as_millis() as u64 }),
                        Some(Order::Line(PhoneCommand::Restore(method))) => json!({ "c": "restore", "method": method }),
                        Some(Order::Select(sim)) => json!({ "c": "select", "sim": sim }),
                        // 回線からの切り替えの依頼は hub が処理するので、スマホへは届かない
                        Some(Order::Line(PhoneCommand::Select)) => continue,
                        None => return Ok("stopped".into()),
                    };
                    write.write_all(format!("{line}\n").as_bytes()).await?;
                }
            }
        }
    }

    /// 次の報告。JSON でない行(OS の警告など)は、ログに残して読み飛ばす。
    async fn next(&self, read: &mut BufReader<tokio::net::tcp::OwnedReadHalf>) -> io::Result<Option<Report>> {
        use tokio::io::AsyncReadExt;
        loop {
            let mut line = Vec::new();
            (&mut *read).take(LINE_LIMIT).read_until(b'\n', &mut line).await?;
            if line.is_empty() {
                return Ok(None);
            }
            match serde_json::from_slice(&line) {
                Ok(report) => return Ok(Some(report)),
                Err(_) => log(&format!("{}: {}", self.name, String::from_utf8_lossy(&line).trim())),
            }
        }
    }
}

impl Phone for Android {
    fn run<'a>(&'a self, commands: mpsc::Receiver<Order>, events: mpsc::Sender<Signal>) -> BoxFuture<'a, ()> {
        Box::pin(self.supervise(commands, events))
    }

    fn open<'a>(&'a self, target: &'a Target, families: &'a [Family]) -> BoxFuture<'a, Result<Tunnel, OpenError>> {
        Box::pin(async move {
            let socket = self.socket.read().unwrap_or_else(|e| e.into_inner()).clone().ok_or(OpenError::PhoneLost)?;
            let stream = self.adb.service(&self.serial, &format!("localabstract:{socket}")).await.map_err(|_| OpenError::PhoneLost)?;
            Tunnel::open(stream, target, families).await
        })
    }
}

/// 端末の抜き差しを監視する。adb サーバーがいなければ起動する。
pub async fn track(adb: Adb, retry: Duration, devices: watch::Sender<Devices>) {
    loop {
        let result: io::Result<()> = async {
            let mut tracker = adb.track_or_start().await?;
            loop {
                let list = tracker.next().await?;
                devices.send_if_modified(|old| *old != list && { *old = list; true });
            }
        }
        .await;
        if let Err(e) = result {
            log(&format!("adb server: {e}"));
        }
        devices.send_if_modified(|old| !std::mem::take(old).is_empty());
        clock::sleep(retry).await;
    }
}
