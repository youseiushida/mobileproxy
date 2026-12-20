//! `--check`。動かす前に足りないものを調べ、直し方を示す。スマホの設定は変えない。

use crate::clock;
use crate::config::Config;
use crate::phone::adb::{Adb, Devices};
use std::io;

const INSTALL_ADB: &str = if cfg!(windows) {
    "winget install Google.PlatformTools を実行し、端末を開き直す"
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
    report.line("設定", Ok("読めた".into()));
    report.line("agent", match std::fs::metadata(&config.adb.agent) {
        Ok(_) => Ok(config.adb.agent.display().to_string()),
        Err(e) => Err((format!("{}: {e}", config.adb.agent.display()), "agent/build.sh で作る".into())),
    });

    let adb = Adb { port: config.adb.port, program: config.adb.program.clone() };
    let devices = match devices(&adb, config).await {
        Ok(devices) => devices,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let fix = format!("{INSTALL_ADB}。入れてあるなら、adb.program に場所を書く");
            report.line("adb", Err((format!("{} が見つからない", adb.program.display()), fix)));
            return false;
        }
        Err(e) => {
            report.line("adb", Err((e.to_string(), format!("{} -P {} start-server を手で動かし、出る内容を見る", adb.program.display(), adb.port))));
            return false;
        }
    };
    report.line("adb", Ok(format!("ポート {} で動いている", adb.port)));

    for phone in &config.phone {
        let result = match devices.get(&phone.serial).map(String::as_str) {
            Some("device") => version(&adb, &phone.serial).await,
            state => Err(advice(state.unwrap_or("absent"))),
        };
        report.line(&format!("スマホ {}", phone.id), result);
    }

    let mut unknown: Vec<_> = devices.iter().filter(|(serial, _)| config.phone.iter().all(|p| p.serial != **serial)).collect();
    unknown.sort();
    for (serial, state) in unknown {
        let what = match state.as_str() {
            "device" => property(&adb, serial, "ro.product.model").await.unwrap_or_default(),
            state => advice(state).0,
        };
        println!("--  設定に無い端末: {serial}  {what}\n      → 使うなら、[[phone]] の serial にこの番号を書く");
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

async fn property(adb: &Adb, serial: &str, name: &str) -> io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut out = String::new();
    adb.service(serial, &format!("exec:getprop {name}")).await?.take(1024).read_to_string(&mut out).await?;
    Ok(out.trim().into())
}

async fn version(adb: &Adb, serial: &str) -> Result<String, (String, String)> {
    let read = async { io::Result::Ok((property(adb, serial, "ro.product.model").await?, property(adb, serial, "ro.build.version.sdk").await?)) };
    match read.await {
        Ok((model, sdk)) if sdk.parse().is_ok_and(|n: u32| n >= MIN_SDK) => Ok(format!("{model}、使える")),
        Ok((model, sdk)) => Err((format!("{model}、Android の API {sdk}"), format!("Android 12(API {MIN_SDK})以上のスマホを使う"))),
        Err(e) => Err((e.to_string(), "挿し直す".into())),
    }
}

/// adb の言う状態の意味と、直し方。
fn advice(state: &str) -> (String, String) {
    let (meaning, fix) = match state {
        "absent" => ("見つからない", "USB でつなぎ、スマホの開発者向けオプションで「USB デバッグ」をオンにする。つないであるなら、serial が adb devices の番号と同じか見る"),
        "unauthorized" | "authorizing" => ("許可されていない", "スマホの画面で「USB デバッグを許可」を押す(「このパソコンからの USB デバッグを常に許可」にも印を付ける)"),
        "offline" | "connecting" | "detached" => ("応答が無い", "挿し直す。直らなければ、スマホを再起動する"),
        s if s.starts_with("no permissions") => (
            "USB を使う権限が無い",
            "sudo usermod -aG plugdev $USER を実行し、ログインし直して adb kill-server。直らなければ android-sdk-platform-tools-common を入れて挿し直す",
        ),
        _ => ("通常の起動ではない", "スマホを普通に起動し直す"),
    };
    (format!("{meaning}({state})"), fix.into())
}

#[cfg(test)]
mod tests {
    use super::advice;

    #[test]
    fn 状態ごとに直し方を示す() {
        for (state, want) in [
            ("absent", "USB でつなぎ"),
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
