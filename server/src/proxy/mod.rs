//! プロキシサーバー。どちらの形式でも、回線が使えなければ別の回線に替えずに拒否する。

pub mod auth;
mod http;
mod socks5;

use crate::clock;
use crate::config::Protocol;
use crate::fleet::Fleet;
use crate::line::actor::{Lease, Refusal};
use crate::relay::{Target, Tunnel};
use auth::Users;
use std::io;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;

pub struct Proxy {
    pub fleet: Arc<Fleet>,
    pub users: Users,
    pub handshake: Duration,
    pub idle: Duration,
}

/// 拒否した理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Denied {
    UnknownLine,
    Line(Refusal),
}

impl Denied {
    fn name(self) -> &'static str {
        match self {
            Self::UnknownLine => "unknown_line",
            Self::Line(r) => r.name(),
        }
    }
}

impl Proxy {
    /// 利用者の接続 1 本を受け持つ。途中でやめただけのことが多いので、個々の失敗は記録しない。
    pub async fn handle(self: Arc<Self>, client: TcpStream, protocol: Protocol) {
        let _ = match protocol {
            Protocol::Http => http::serve(&self, client).await,
            Protocol::Socks5 => socks5::serve(&self, client).await,
        };
    }

    async fn open(&self, line: &str, target: &Target) -> Result<(Tunnel, Lease), Denied> {
        let line = self.fleet.line(line).ok_or(Denied::UnknownLine)?;
        line.open(target).await.map_err(Denied::Line)
    }

    /// 終わるまで中継する。正常に終わらなければ RST で閉じ、途中で切れたことを利用者に伝える。
    async fn relay(&self, mut client: TcpStream, (tunnel, mut lease): (Tunnel, Lease), first: Vec<u8>) -> io::Result<()> {
        let result = tokio::select! {
            r = tunnel.splice(&mut client, first, self.idle) => r,
            _ = lease.revoked() => Err(io::ErrorKind::ConnectionAborted.into()),
        };
        if result.is_err() {
            client.set_zero_linger()?;
        }
        result
    }

    async fn in_time<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        clock::within(self.handshake, work).await.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    }
}
