//! 1 台のサーバーにつながったスマホのモバイル回線を、プロキシとして提供する。
//! 全体の形は docs/designs/20261220_mobileproxy-design_architecture.md。

mod accept;
mod api;
mod check;
mod clock;
mod config;
mod events;
mod fleet;
mod http;
mod line;
mod observer;
mod phone;
mod proxy;
mod relay;
mod store;
mod tls;
#[cfg(test)]
mod tests;

use line::actor::{LineSpec, spawn};
use phone::Phone;
use phone::hub::{self, Member};
use phone::adb::{Adb, Devices};
use phone::android::{Android, track};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::PemObject;
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// 運用者向けの記録。利用者の宛先や認証情報は出さない。
pub fn log(message: &str) {
    eprintln!("{} {message}", clock::unix_ms());
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match &args[..] {
        [path] if !path.starts_with('-') => run(Path::new(path)).await,
        [flag, path] if flag == "--check" => match config::load(Path::new(path)) {
            Ok((config, _)) if check::run(&config).await => Ok(()),
            Ok(_) => std::process::exit(1),
            Err(e) => Err(e),
        },
        _ => Err("使い方: mpxd [--check] <設定ファイル>".into()),
    };
    if let Err(e) = result {
        eprintln!("mpxd: {e}");
        std::process::exit(1);
    }
}

async fn run(path: &Path) -> Result<(), String> {
    let (config, credentials) = config::load(path)?;
    let started = clock::unix_ms();
    let agent: Arc<[u8]> = std::fs::read(&config.adb.agent).map_err(|e| format!("{}: {e}", config.adb.agent.display()))?.into();
    let store = Arc::new(store::Store::load(&config.state).map_err(|e| e.to_string())?);
    let events = Arc::new(events::EventLog::new(config.api.events, started));
    let observer = Arc::new(observer::HttpsObserver::new(config.endpoints()?, config.deadlines.observe.0).map_err(|e| e.to_string())?);
    let tls = config.api.tls.as_ref().map(acceptor).transpose()?;

    // 待ち受けられなければ、回線に触る前に止まる
    let api_listener = bind(config.api.bind).await?;
    let mut listeners = Vec::new();
    for l in &config.listener {
        listeners.push((bind(l.bind).await?, l.protocol, l.max_connections));
    }

    let adb = Adb { port: config.adb.port, program: config.adb.program.clone() };
    let (found, devices) = watch::channel(Devices::new());
    tokio::spawn(track(adb.clone(), config.adb.retry.0, found));
    let mut lines = BTreeMap::new();
    for phone in &config.phone {
        let android: Arc<dyn Phone> = Arc::new(Android::new(
            phone.id.clone(),
            phone.serial.clone(),
            adb.clone(),
            devices.clone(),
            agent.clone(),
            config.deadlines.agent_start.0,
            config.adb.retry.0,
        ));
        let mut members = Vec::new();
        for l in config.line.iter().filter(|l| l.phone == phone.id) {
            let (commands, command_rx) = tokio::sync::mpsc::channel(64);
            let (event_tx, line_events) = tokio::sync::mpsc::channel(64);
            members.push(Member { line: l.id.clone(), sim: l.sim, events: event_tx, commands: command_rx });
            let spec = LineSpec {
                id: l.id.clone(),
                phone_id: phone.id.clone(),
                sim: l.sim,
                phone: android.clone(),
                commands,
                events: line_events,
                families: l.families.clone(),
                max_connections: l.max_connections,
                connect: config.deadlines.connect.0,
                policy: config.policy(),
            };
            lines.insert(l.id.clone(), spawn(spec, observer.clone(), events.clone(), store.clone()));
        }
        if !members.is_empty() {
            hub::spawn(phone.id.clone(), android, members, store.clone());
        }
    }

    let fleet = Arc::new(fleet::Fleet::new(lines, config.pool.min_ready, started));
    let handshake = config.deadlines.handshake.0;
    let api = Arc::new(api::Api { fleet: fleet.clone(), events, token: credentials.api_token, handshake, tls });
    let retry = config.deadlines.accept_retry.0;
    tokio::spawn(accept::serve(api_listener, config.api.max_connections, retry, move |c| api.clone().handle(c)));
    let proxy = Arc::new(proxy::Proxy {
        fleet,
        users: proxy::auth::Users(credentials.users),
        handshake,
        idle: config.deadlines.idle.0,
    });
    for (listener, protocol, max_connections) in listeners {
        let proxy = proxy.clone();
        tokio::spawn(accept::serve(listener, max_connections, retry, move |c| proxy.clone().handle(c, protocol)));
    }
    log("started");
    // 終わるときに特別な後始末は不要。接続が切れれば、agent が回線を復帰させて終わる
    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())
}

async fn bind(address: SocketAddr) -> Result<TcpListener, String> {
    TcpListener::bind(address).await.map_err(|e| format!("{address} で待ち受けられない: {e}"))
}

fn acceptor(tls: &config::Tls) -> Result<TlsAcceptor, String> {
    let wrong = |p: &Path, e: &dyn std::fmt::Display| format!("{}: {e}", p.display());
    let chain = CertificateDer::pem_file_iter(&tls.certificate)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| wrong(&tls.certificate, &e))?;
    let key = PrivateKeyDer::from_pem_file(&tls.key).map_err(|e| wrong(&tls.key, &e))?;
    let config = ServerConfig::builder_with_provider(tls::provider())
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_no_client_auth().with_single_cert(chain, key))
        .map_err(|e| wrong(&tls.certificate, &e))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}
