//! 設定の読み込み。既定値は持たない。欠けた項目も知らない項目もエラーにする。

use crate::line::machine::Policy;
use crate::line::tuner::{Method, ladder};
use crate::observer::{Endpoint, Format};
use crate::phone::SimId;
use crate::proxy::auth::LINE_MARK;
use crate::relay::{Family, Target};
use serde::{Deserialize, Deserializer};
use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub credentials: PathBuf,
    pub state: PathBuf,
    pub adb: AdbConfig,
    pub api: Api,
    pub pool: Pool,
    pub deadlines: Deadlines,
    pub observe: Observe,
    pub rotation: Rotation,
    pub observer: Vec<Observer>,
    pub listener: Vec<Listener>,
    pub phone: Vec<Phone>,
    pub line: Vec<Line>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdbConfig {
    pub program: PathBuf,
    pub port: u16,
    pub agent: PathBuf,
    pub retry: Span,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Api {
    pub bind: SocketAddr,
    pub max_connections: usize,
    pub events: usize,
    /// ループバック以外で待ち受けるなら必須。
    pub tls: Option<Tls>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub certificate: PathBuf,
    pub key: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    pub min_ready: usize,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Deadlines {
    pub agent_start: Span,
    pub accept_retry: Span,
    pub handshake: Span,
    pub connect: Span,
    pub idle: Span,
    pub drain: Span,
    pub cut: Span,
    pub restore: Span,
    pub select: Span,
    pub observe: Span,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observe {
    pub recheck: Span,
    pub retry: Span,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rotation {
    pub methods: Vec<Method>,
    pub holds: Vec<Span>,
    pub probe_lighter_every: u32,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "format", rename_all = "lowercase", deny_unknown_fields)]
pub enum Observer {
    Text { url: String },
    Json { url: String, field: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Listener {
    pub bind: SocketAddr,
    pub protocol: Protocol,
    pub max_connections: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Http,
    Socks5,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phone {
    pub id: String,
    /// `adb devices` に出る番号。
    pub serial: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Line {
    pub id: String,
    pub phone: String,
    /// スマホの中で SIM を区別する番号。`mpxd --check` が表示する。
    pub sim: SimId,
    /// 使う種類と優先の順。
    pub families: Vec<Family>,
    pub max_connections: usize,
}

/// 認証情報。設定とは別のファイルに置く。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    pub api_token: String,
    pub users: BTreeMap<String, String>,
}

/// `90s`、`500ms`、`2m` の形で書く長さ。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span(pub Duration);

impl<'de> Deserialize<'de> for Span {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        let split = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
        let (number, unit) = text.split_at(split);
        let scale = match unit {
            "ms" => 1,
            "s" => 1000,
            "m" => 60_000,
            _ => 0,
        };
        match number.parse::<u32>() {
            Ok(n) if scale > 0 => Ok(Self(Duration::from_millis(u64::from(n) * scale))),
            _ => Err(serde::de::Error::custom(format!("時間は 90s、500ms、2m のように書く: {text:?}"))),
        }
    }
}

pub fn load(path: &Path) -> Result<(Config, Credentials), String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let mut config: Config = toml::from_str(&read(path)?).map_err(|e| format!("{}: {e}", path.display()))?;
    // 相対パスは設定ファイルの場所から
    let base = path.parent().unwrap_or(Path::new("."));
    let tls = config.api.tls.iter_mut().flat_map(|t| [&mut t.certificate, &mut t.key]);
    for p in [&mut config.credentials, &mut config.state, &mut config.adb.agent].into_iter().chain(tls) {
        *p = base.join(&*p);
    }
    // エラーに設定の内容を出さない。toml のエラーをそのまま表示すると、誤った行が引用される
    let credentials: Credentials = toml::from_str(&read(&config.credentials)?)
        .map_err(|e| format!("{}: {}", config.credentials.display(), e.message()))?;
    config.check(&credentials)?;
    Ok((config, credentials))
}

fn unique<'a>(what: &str, ids: impl Iterator<Item = &'a str>) -> Result<HashSet<&'a str>, String> {
    let mut seen = HashSet::new();
    for id in ids {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')) {
            return Err(format!("{what} {id:?}: 使えるのは英数字と - _ . だけ"));
        }
        if !seen.insert(id) {
            return Err(format!("{what} {id:?} が重複している"));
        }
    }
    Ok(seen)
}

impl Config {
    fn check(&self, credentials: &Credentials) -> Result<(), String> {
        let phones = unique("phone.id", self.phone.iter().map(|p| p.id.as_str()))?;
        if self.phone.iter().map(|p| &p.serial).collect::<HashSet<_>>().len() != self.phone.len() {
            return Err("phone.serial が重複している".into());
        }
        unique("line.id", self.line.iter().map(|l| l.id.as_str()))?;
        unique("users", credentials.users.keys().map(String::as_str))?;
        let mut used = HashSet::new();
        for line in &self.line {
            if !phones.contains(line.phone.as_str()) {
                return Err(format!("line {:?}: phone {:?} が [[phone]] にない", line.id, line.phone));
            }
            if !used.insert((&line.phone, line.sim)) {
                return Err(format!("line {:?}: phone {:?} の sim {} は、別の回線が使っている", line.id, line.phone, line.sim));
            }
            let families: HashSet<_> = line.families.iter().collect();
            if families.is_empty() || families.len() != line.families.len() {
                return Err(format!("line {:?}: families は 1 つ以上で、重複なしにする", line.id));
            }
            if line.max_connections == 0 {
                return Err(format!("line {:?}: max_connections は 1 以上", line.id));
            }
        }
        if self.line.is_empty() || self.listener.is_empty() || self.observer.is_empty() {
            return Err("line、listener、observer は 1 つ以上".into());
        }
        // 同じスマホの回線は、同時には 1 つしか使えない
        let usable = self.line.iter().map(|l| &l.phone).collect::<HashSet<_>>().len();
        if self.pool.min_ready >= usable {
            return Err(format!(
                "pool.min_ready = {} では、どの回線の IP も変えられない(同時に使える回線は {usable})",
                self.pool.min_ready
            ));
        }
        if self.rotation.methods.is_empty() || self.rotation.holds.is_empty() {
            return Err("rotation.methods と rotation.holds は 1 つ以上".into());
        }
        if self.api.events == 0 || self.api.max_connections == 0 || self.listener.iter().any(|l| l.max_connections == 0) {
            return Err("api.events、api.max_connections、listener.max_connections は 1 以上".into());
        }
        if !self.api.bind.ip().is_loopback() && self.api.tls.is_none() {
            return Err("api: ループバック以外で待ち受けるには api.tls が必要".into());
        }
        for (name, span) in [
            ("deadlines.idle", self.deadlines.idle),
            ("observe.recheck", self.observe.recheck),
            ("observe.retry", self.observe.retry),
            ("adb.retry", self.adb.retry),
            ("deadlines.accept_retry", self.deadlines.accept_retry),
        ] {
            if span.0.is_zero() {
                return Err(format!("{name} は 0 より大きくする"));
            }
        }
        let secrets = credentials.users.values().chain([&credentials.api_token]);
        if credentials.users.is_empty() || secrets.into_iter().any(|s| s.len() < 16) {
            return Err("認証情報: users は 1 人以上。パスワードと api_token は 16 文字以上".into());
        }
        if let Some(user) = credentials.users.keys().find(|u| u.contains(LINE_MARK)) {
            return Err(format!("users {user:?}: 名前に {LINE_MARK:?} は使えない"));
        }
        self.endpoints().map(drop)
    }

    pub fn endpoints(&self) -> Result<Vec<Endpoint>, String> {
        self.observer.iter().map(endpoint).collect()
    }

    pub fn policy(&self) -> Policy {
        let holds: Vec<_> = self.rotation.holds.iter().map(|s| s.0).collect();
        Policy {
            ladder: ladder(&self.rotation.methods, &holds),
            probe_lighter_every: self.rotation.probe_lighter_every,
            drain: self.deadlines.drain.0,
            cut: self.deadlines.cut.0,
            restore: self.deadlines.restore.0,
            select: self.deadlines.select.0,
            observe_retry: self.observe.retry.0,
            recheck: self.observe.recheck.0,
        }
    }
}

fn endpoint(observer: &Observer) -> Result<Endpoint, String> {
    let (url, format) = match observer {
        Observer::Text { url } => (url, Format::Text),
        Observer::Json { url, field } => (url, Format::Json { field: field.clone() }),
    };
    let parse = || {
        let rest = url.strip_prefix("https://")?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host, port.parse().ok()?),
            None => (authority, 443),
        };
        let path = path.bytes().all(|b| b.is_ascii_graphic()).then(|| format!("/{path}"))?;
        Some(Endpoint { target: Target::new(host, port)?, path, format })
    };
    parse().ok_or_else(|| format!("observer.url {url:?}: https://ホスト名/… のように書く"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../config.example.toml");
    const CREDENTIALS: &str = include_str!("../credentials.example.toml");

    fn check(text: &str) -> Result<(), String> {
        let config: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        config.check(&toml::from_str(CREDENTIALS).unwrap())
    }

    #[test]
    fn サンプルはそのまま読める() {
        check(EXAMPLE).unwrap();
    }

    #[test]
    fn 欠けた項目と知らない項目を拒否する() {
        for line in EXAMPLE.lines().filter(|l| l.contains(" = ") && !l.starts_with('#')) {
            assert!(check(&EXAMPLE.replacen(line, "", 1)).is_err(), "無くても通った: {line}");
        }
        assert!(check(&EXAMPLE.replace("[pool]", "[pool]\nextra = 1")).is_err());
    }

    #[test]
    fn 動かせない組み合わせを拒否する() {
        for (from, to) in [
            ("min_ready = 0", "min_ready = 1"),
            ("bind = \"127.0.0.1:8081\"", "bind = \"0.0.0.0:8081\""),
            ("phone = \"pixel8a\"", "phone = \"other\""),
            ("recheck = \"60s\"", "recheck = \"0s\""),
            ("recheck = \"60s\"", "recheck = \"60\""),
            ("url = \"https://", "url = \"http://"),
        ] {
            assert!(EXAMPLE.contains(from), "サンプルに無い: {from}");
            assert!(check(&EXAMPLE.replacen(from, to, 1)).is_err(), "通った: {to}");
        }
        let second = |sim: u32| format!("{EXAMPLE}\n[[line]]\nid = \"b\"\nphone = \"pixel8a\"\nsim = {sim}\nfamilies = [\"ipv4\"]\nmax_connections = 1\n");
        check(&second(2)).unwrap();
        assert!(check(&second(1)).unwrap_err().contains("別の回線"));
        assert!(check(&second(2).replace("min_ready = 0", "min_ready = 1")).unwrap_err().contains("同時に使える回線は 1"));
    }
}
