//! adb サーバーとの会話。`adb` の実行ファイルは、サーバーの起動にだけ使う。

use crate::log;
use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::process::Command;

#[derive(Clone, Debug)]
pub struct Adb {
    /// adb サーバーのポート。必ずこのサーバー自身のもの。
    pub port: u16,
    pub program: PathBuf,
}

/// シリアル番号 → 状態(`device`、`unauthorized`、`offline` など)。
pub type Devices = HashMap<String, String>;

impl Adb {
    async fn start_server(&self) -> io::Result<()> {
        let status = Command::new(&self.program)
            .args(["-P", &self.port.to_string(), "start-server"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await?;
        status.success().then_some(()).ok_or_else(|| io::Error::other(format!("{} -P {} start-server: {status}", self.program.display(), self.port)))
    }

    async fn connect(&self) -> io::Result<TcpStream> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    /// 端末の一覧を受け取り続ける。変化があるたびに `next` が返る。
    async fn track(&self) -> io::Result<Tracker> {
        let mut stream = self.connect().await?;
        request(&mut stream, "host:track-devices").await?;
        Ok(Tracker(stream))
    }

    /// adb サーバーがいなければ、起動してから受け取り始める。
    pub async fn track_or_start(&self) -> io::Result<Tracker> {
        match self.track().await {
            Ok(tracker) => Ok(tracker),
            Err(e) => {
                log(&format!("adb server: {e}; starting it"));
                self.start_server().await?;
                self.track().await
            }
        }
    }

    /// 端末の中のサービスにつなぐ。
    pub async fn service(&self, serial: &str, service: &str) -> io::Result<TcpStream> {
        let mut stream = self.connect().await?;
        request(&mut stream, &format!("host:transport:{serial}")).await?;
        request(&mut stream, service).await?;
        Ok(stream)
    }

    /// ファイルを置く。
    pub async fn push(&self, serial: &str, content: &[u8], path: &str) -> io::Result<()> {
        const READ_ONLY_FILE: u32 = 0o100444;
        let mut s = self.service(serial, "sync:").await?;
        let name = format!("{path},{READ_ONLY_FILE}");
        let mut message = Vec::with_capacity(content.len() + 1024);
        let mut part = |id: &[u8; 4], n: usize, body: &[u8]| {
            message.extend_from_slice(id);
            message.extend_from_slice(&(n as u32).to_le_bytes());
            message.extend_from_slice(body);
        };
        part(b"SEND", name.len(), name.as_bytes());
        content.chunks(64 * 1024).for_each(|c| part(b"DATA", c.len(), c));
        part(b"DONE", 0, &[]);
        s.write_all(&message).await?;
        let mut head = [0; 8];
        s.read_exact(&mut head).await?;
        if &head[..4] == b"OKAY" {
            return Ok(());
        }
        let mut why = String::new();
        s.take(1024).read_to_string(&mut why).await?;
        Err(io::Error::other(format!("adb push: {why}")))
    }
}

pub struct Tracker(TcpStream);

impl Tracker {
    pub async fn next(&mut self) -> io::Result<Devices> {
        let list = block(&mut self.0).await?;
        Ok(list.lines().filter_map(|l| l.split_once('\t')).map(|(serial, state)| (serial.into(), state.into())).collect())
    }
}

async fn block(s: &mut TcpStream) -> io::Result<String> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let mut len = [0; 4];
    s.read_exact(&mut len).await?;
    let len = std::str::from_utf8(&len).ok().and_then(|h| usize::from_str_radix(h, 16).ok()).ok_or_else(invalid)?;
    let mut body = vec![0; len];
    s.read_exact(&mut body).await?;
    String::from_utf8(body).map_err(|_| invalid())
}

async fn request(s: &mut TcpStream, service: &str) -> io::Result<()> {
    s.write_all(format!("{:04x}{service}", service.len()).as_bytes()).await?;
    let mut status = [0; 4];
    s.read_exact(&mut status).await?;
    if &status == b"OKAY" { Ok(()) } else { Err(io::Error::other(format!("adb: {}", block(s).await?))) }
}
