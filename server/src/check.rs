//! `--check`。動かす前に足りないものを調べ、対処方法を示す。スマホの設定は変えない(SIM の一覧を読むために、agent は送る)。

use crate::clock;
use crate::config::Config;
use crate::phone::adb::{Adb, Devices};
use crate::phone::android::REMOTE;
use crate::phone::{Sim, SimId};
use serde::Deserialize;
use std::io;

const INSTALL_ADB: &str = if cfg!(windows) {
    "winget install Google.PlatformTools を実行し、ターミナルを開き直す"
} else if cfg!(target_os = "macos") {
    "brew install android-platform-tools を実行する"
} else {
    "sudo apt install adb を実行する(Debian / Ubuntu の場合)"
};

/// agent が使う機能がそろうのは Android 12 から。`agent/build.sh` の `--min-api` と同じ。
const MIN_SDK: u32 = 31;

struct Report {
    ok: bool,
}

impl Report {
    fn line(&mut self, subject: &str, result: Result<String, (String, String)>) {
        match result {
            Ok(state) => println!("OK  {subject}: {state}"),
            Err((state, fix)) => {
                self.ok = false;
                println!("NG  {subject}: {state}\n      → {fix}");
            }
        }
    }
}

/// すべてそろっていれば true。
pub async fn run(config: &Config) -> bool {
    let mut report = Report { ok: true };
    report.line("設定", Ok("問題なし".into()));
    report.line("agent", match std::fs::metadata(&config.adb.agent) {
        Ok(_) => Ok(config.adb.agent.display().to_string()),
        Err(e) => Err((format!("{}: {e}", config.adb.agent.display()), "agent/build.sh でビルドする".into())),
    });

    let adb = Adb { port: config.adb.port, program: config.adb.program.clone() };
    let devices = match devices(&adb, config).await {
        Ok(devices) => devices,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let fix = format!("{INSTALL_ADB}。インストール済みなら、adb.program にパスを書く");
            report.line("adb", Err((format!("{} が見つからない", adb.program.display()), fix)));
            return false;
        }
        Err(e) => {
            report.line("adb", Err((e.to_string(), format!("{} -P {} start-server を実行し、エラーの内容を確認する", adb.program.display(), adb.port))));
            return false;
        }
    };
    report.line("adb", Ok(format!("ポート {} で動いている", adb.port)));

    let agent = std::fs::read(&config.adb.agent).ok();
    for phone in &config.phone {
        let result = match devices.get(&phone.serial).map(String::as_str) {
            Some("device") => version(&adb, &phone.serial).await,
            state => Err(advice(state.unwrap_or("absent"))),
        };
        let usable = result.is_ok();
        report.line(&format!("スマホ {}", phone.id), result);
        let Some(agent) = agent.as_ref().filter(|_| usable) else { continue };
        let listed = clock::within(config.deadlines.agent_start.0, sims(&adb, &phone.serial, agent)).await;
        let Ok(Ok(Sims { sims, data_sim })) = listed else {
            let why = listed.map_or("deadlines.agent_start 以内に応答が無い".into(), |r| r.err().map_or(String::new(), |e| e.to_string()));
            report.line(&format!("スマホ {} の SIM", phone.id), Err((why, "スマホのロックを解除し、USB ケーブルを挿し直す".into())));
            continue;
        };
        for sim in &sims {
            println!("      SIM {}: {}", sim.id, describe(sim, data_sim));
        }
        for line in config.line.iter().filter(|l| l.phone == phone.id) {
            report.line(&format!("回線 {}", line.id), match sims.iter().find(|s| s.id == line.sim) {
                Some(sim) => Ok(format!("スマホ {} の SIM {}({})", phone.id, sim.id, sim.name)),
                None => Err((format!("スマホ {} に SIM {} が無い", phone.id, line.sim), "[[line]] の sim に、上に表示した SIM の番号を書く".into())),
            });
        }
    }

    let mut unknown: Vec<_> = devices.iter().filter(|(serial, _)| config.phone.iter().all(|p| p.serial != **serial)).collect();
    unknown.sort();
    for (serial, state) in unknown {
        let what = match state.as_str() {
            "device" => property(&adb, serial, "ro.product.model").await.unwrap_or_default(),
            state => advice(state).0,
        };
        println!("--  未登録の端末: {serial}  {what}\n      → 使う場合は、[[phone]] の serial にこのシリアル番号を書く");
    }
    report.ok
}

/// つながっている端末。設定にある端末が接続の途中なら、落ち着くまで待つ。
async fn devices(adb: &Adb, config: &Config) -> io::Result<Devices> {
    let mut tracker = adb.track_or_start().await?;
    let mut list = tracker.next().await?;
    let settling = |list: &Devices| {
        config.phone.iter().any(|p| matches!(list.get(&p.serial).map(String::as_str), Some("offline" | "connecting" | "authorizing")))
    };
    let wait = clock::within(config.deadlines.agent_start.0, async {
        while settling(&list) {
            list = tracker.next().await?;
        }
        io::Result::Ok(())
    });
    if let Ok(result) = wait.await {
        result?;
    }
    Ok(list)
}

#[derive(Deserialize)]
struct Sims {
    sims: Vec<Sim>,
    data_sim: Option<SimId>,
}

/// agent に、保存されている SIM の一覧を出させる。
async fn sims(adb: &Adb, serial: &str, agent: &[u8]) -> io::Result<Sims> {
    use tokio::io::AsyncReadExt;
    adb.push(serial, agent, REMOTE).await?;
    let mut out = String::new();
    let command = format!("exec:CLASSPATH={REMOTE} app_process / mproxy.MainKt --sims 2>&1");
    adb.service(serial, &command).await?.take(64 * 1024).read_to_string(&mut out).await?;
    out.lines().find_map(|line| serde_json::from_str(line).ok()).ok_or_else(|| io::Error::other("SIM の一覧を読めない"))
}

fn describe(sim: &Sim, data_sim: Option<SimId>) -> String {
    let kind = if sim.embedded { "eSIM" } else { "SIM カード" };
    let state = if !sim.active { "、無効(指示があれば有効にする)" } else if data_sim == Some(sim.id) { "、有効、データ用" } else { "、有効" };
    format!("{}({kind}{state})", sim.name)
}

async fn property(adb: &Adb, serial: &str, name: &str) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut out = String::new();
    adb.service(serial, &format!("exec:getprop {name}")).await?.take(1024).read_to_string(&mut out).await?;
    Ok(out.trim().into())
}

async fn version(adb: &Adb, serial: &str) -> Result<String, (String, String)> {
    let read = async { io::Result::Ok((property(adb, serial, "ro.product.model").await?, property(adb, serial, "ro.build.version.sdk").await?)) };
    match read.await {
        Ok((model, sdk)) if sdk.parse().is_ok_and(|n: u32| n >= MIN_SDK) => Ok(format!("{model}、使用可能")),
        Ok((model, sdk)) => Err((format!("{model}、Android の API {sdk}"), format!("Android 12(API {MIN_SDK})以上のスマホを使う"))),
        Err(e) => Err((e.to_string(), "USB ケーブルを挿し直す".into())),
    }
}

/// adb が返す状態の意味と、対処方法。
fn advice(state: &str) -> (String, String) {
    let (meaning, fix) = match state {
        "absent" => ("見つからない", "USB で接続し、スマホの開発者向けオプションで「USB デバッグ」をオンにする。接続済みなら、serial が adb devices の表示と同じか確認する"),
        "unauthorized" | "authorizing" => ("許可されていない", "スマホの画面で「USB デバッグを許可」を押す(「このパソコンからの USB デバッグを常に許可」にもチェックを入れる)"),
        "offline" | "connecting" | "detached" => ("応答がない", "USB ケーブルを挿し直す。直らなければ、スマホを再起動する"),
        s if s.starts_with("no permissions") => (
            "USB を使う権限がない",
            "sudo usermod -aG plugdev $USER を実行し、ログインし直して adb kill-server。直らなければ android-sdk-platform-tools-common をインストールし、USB ケーブルを挿し直す",
        ),
        _ => ("通常モードで起動していない", "スマホを通常モードで起動し直す"),
    };
    (format!("{meaning}({state})"), fix.into())
}

#[cfg(test)]
mod tests {
    use super::{Sim, advice, describe};

    #[test]
    fn simの状態を示す() {
        let sim = |active| Sim { id: 2, name: "au".into(), carrier: 1, embedded: true, active };
        assert_eq!(describe(&sim(true), Some(2)), "au(eSIM、有効、データ用)");
        assert_eq!(describe(&sim(true), Some(1)), "au(eSIM、有効)");
        assert!(describe(&sim(false), None).starts_with("au(eSIM、無効"));
    }

    #[test]
    fn 状態ごとに対処方法を示す() {
        for (state, want) in [
            ("absent", "USB で接続し"),
            ("unauthorized", "許可"),
            ("offline", "挿し直す"),
            ("no permissions (user in plugdev group; are your udev rules wrong?)", "plugdev"),
            ("recovery", "起動し直す"),
        ] {
            let (meaning, fix) = advice(state);
            assert!(meaning.contains(state) && fix.contains(want), "{state}: {fix}");
        }
    }
}
