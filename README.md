# mobileproxy

USB でつないだ Android スマホのモバイル回線を、IP を変えられる HTTP / SOCKS5 プロキシにする。

```
クライアント ──HTTP / SOCKS5──▶ mpxd(PC) ──USB──▶ スマホ ──モバイル回線──▶ インターネット
```

```console
$ curl -x http://127.0.0.1:8080 -U 'alice-line-povo:<パスワード>' https://icanhazip.com/
203.0.113.5
$ curl -X POST -H 'Authorization: Bearer <api_token>' http://127.0.0.1:8081/lines/povo/rotate
{"joined":false,"operation":1797777719927001}
$ curl -x http://127.0.0.1:8080 -U 'alice-line-povo:<パスワード>' https://icanhazip.com/    # 約 4 秒後
203.0.113.87
```

- スマホにアプリを入れる必要も、root にする必要もない。
- モバイル回線が使えないときはエラーを返す。自宅の回線に切り替わることはない。
- IP が実際に変わったかを、外部のサービスで確認してから通知する。

## 状態

個人で開発中。**スマホ 1 台での動作は確認済み**([テスト結果](docs/measurements/20261221_mobileproxy-implementation_end-to-end.md))。

| | 確認済み | 未確認 |
|---|---|---|
| スマホ | Pixel 8a(Android 16) | ほかの機種 |
| 回線 | au、povo(LTE)。1 台に eSIM 2 つを入れた切り替えも | ほかの通信会社、5G、eSIM 3 つ以上、SIM カード |
| サーバー | Windows 11、Linux(Docker。スマホは Windows 経由で接続) | Linux にスマホを USB で直接接続した場合 |
| 使い方 | 100 本の同時接続、IP の連続変更 | 2 台以上の同時使用、数日以上の連続稼働、使用中の USB ケーブルの抜き差し |

非対応: UDP(HTTP/3 など)、1 台のスマホの複数の SIM の同時使用(切り替えは可能)、iPhone、USB モデム。

## 目次

- [必要なもの](#必要なもの)
- [インストール](#インストール)
- [使い方](#使い方)
- [セキュリティ](#セキュリティ)
- [ドキュメント](#ドキュメント)
- [開発](#開発)
- [謝辞](#謝辞)
- [コントリビュート](#コントリビュート)
- [ライセンス](#ライセンス)

## 必要なもの

実行に必要なもの:

- Android 12 以上のスマホと、データ通信対応の USB ケーブル
- `adb`(Google の Android SDK Platform-Tools)

| OS | `adb` の入れ方 |
|---|---|
| Windows | `winget install Google.PlatformTools`。その後、ターミナルを開き直す |
| Debian / Ubuntu | `sudo apt install adb` と `sudo usermod -aG plugdev $USER`。その後、ログインし直す |

ビルドに必要なもの(ビルド済みバイナリの配布はまだない):

- Rust 1.98 以上
- JDK 17、[Kotlin 2.5.0](https://github.com/JetBrains/kotlin/releases/tag/v2.5.0) の `kotlin-compiler-2.5.0.zip` を展開したもの
- Android SDK の `platforms;android-36` と `build-tools;36.1.0`
- Windows では Git Bash(`build.sh` の実行に使う)

## インストール

### 1. ビルドする

```sh
bash agent/build.sh <展開した kotlinc のフォルダ> <Android SDK のフォルダ>   # スマホ側。agent/out/agent.jar ができる
cd server
cargo build --release --locked                                           # PC 側。target/release/mpxd ができる
```

### 2. スマホを接続する

1. 「設定 → デバイス情報 → ビルド番号」を 7 回押し、開発者向けオプションを出す。
2. 開発者向けオプションで「USB デバッグ」をオンにし、PC に接続する。

### 3. 設定する

```sh
cp config.example.toml config.toml
cp credentials.example.toml credentials.toml    # サンプルの値は必ず変更する
target/release/mpxd --check config.toml
```

`--check` は、不足しているものと対処方法を表示する。接続中のスマホのシリアル番号と、スマホの中の SIM の番号も表示されるので、`config.toml` の `serial` と `sim` に書く。

```
OK  adb: ポート 5037 で動いている
OK  スマホ pixel8a: Pixel 8a、使用可能
      SIM 1: povo(eSIM、有効、データ用)
NG  スマホ pixel8b: 見つからない(absent)
      → USB で接続し、スマホの開発者向けオプションで「USB デバッグ」をオンにする。…
--  未登録の端末: 0123456789ABCD  Pixel 8a
      → 使う場合は、[[phone]] の serial にこのシリアル番号を書く
```

各項目の説明は [`config.example.toml`](server/config.example.toml) にある。

### 4. 起動する

```sh
target/release/mpxd config.toml
```

終了は Ctrl-C。PC の起動時に自動で始める方法は[サービスとして動かす](docs/guides/20261221_mobileproxy-server_running-as-a-service.md)を参照。

## 使い方

### プロキシ

使う回線は、ユーザー名で `<利用者>-line-<回線>` のように指定する。

```sh
curl -x http://127.0.0.1:8080    -U 'alice-line-povo:<パスワード>' https://example.com/
curl -x socks5h://127.0.0.1:1080 -U 'alice-line-povo:<パスワード>' https://example.com/
```

スマホを増やすには、`config.toml` に `[[phone]]` と `[[line]]` を追加する。プロキシリストは、回線ごとに 1 行になる。

```
http://alice-line-povo1:<パスワード>@<サーバー>:8080
http://alice-line-povo2:<パスワード>@<サーバー>:8080
```

1 台のスマホで同時に使える IP は 1 つ(IPv4 と IPv6 が各 1 つ)。同じ回線を使うクライアントは同じ IP を共有し、IP を変えるとその回線の接続がすべて切れる。

HTTP プロキシがエラーを返したときは、理由が `X-Mproxy-Error` ヘッダーに入る。

### 1 台のスマホに SIM が複数ある場合

同じ `phone` の `[[line]]` を SIM ごとに書く(`sim` に SIM の番号)。同時に使える回線は 1 台につき 1 つで、ほかの回線は待機(`standby`)になる。使う回線は管理 API で切り替える。保存してあるだけで有効になっていない eSIM も指定でき、切り替えのときに mpxd が有効にする。

```sh
curl -H "$AUTH" -X POST http://127.0.0.1:8081/lines/au/activate    # au を使う。今使っている回線は待機になり、接続は切れる
```

切り替えは 4〜7 秒で終わる(実測)。結果は `activation_finished` イベントで確認する。どの回線を使うかは再起動しても変わらない。スマホの設定でデータ用の SIM を変えても、mpxd が指定の SIM に戻す。

### 管理 API

```sh
AUTH='Authorization: Bearer <api_token>'
curl -H "$AUTH" http://127.0.0.1:8081/lines                                 # 状態と現在の IP
curl -H "$AUTH" -X POST http://127.0.0.1:8081/lines/povo/rotate             # IP を変える
curl -H "$AUTH" -X PUT -d false http://127.0.0.1:8081/lines/povo/enabled    # 無効にする(true で有効)
curl -H "$AUTH" 'http://127.0.0.1:8081/events?after=0'                      # イベント一覧
curl -H "$AUTH" -N -H 'Accept: text/event-stream' http://127.0.0.1:8081/events   # イベントをリアルタイムで受信
```

`rotate` は、IP の変更が終わる前に応答を返す。結果は、`rotation_finished` イベントの `result`(`changed`、`unchanged`、`failed`)で確認する。

エラーの一覧、IP を変える手順、複数のクライアントで使うときの注意は、[クライアント開発ガイド](docs/guides/20261221_mobileproxy-client_integration.md)にある。LLM にクライアントを作らせるときは、このガイドを渡すとよい。

## セキュリティ

- **プロキシへの接続は暗号化されない。** サンプルの設定では、同じ PC からしか接続できない。ほかの PC から使う場合は、VPN など信頼できるネットワークの中だけで使い、インターネットに直接公開しないこと。
- 管理 API をほかの PC から使う場合は、TLS の設定が必須。設定がないと、mpxd は起動しない。
- `credentials.toml` と `config.toml` は `.gitignore` に入れてある。
- IP の確認には外部のサービスを使う。サンプルの設定では第三者のサービスを指定しているので、できれば自分で用意したものに変える。
- USB デバッグを許可すると、PC からスマホの多くの機能を操作できるようになる。普段使いのスマホではなく、専用のスマホを使うことを勧める。
- 回線と接続先の利用規約は、各自で確認すること。

## ドキュメント

| 内容 | リンク |
|---|---|
| 開発方針と対象範囲 | [AGENTS.md](AGENTS.md) |
| 仕組みと設計の理由 | [設計書](docs/designs/20261220_mobileproxy-design_architecture.md) |
| クライアントの作り方 | [クライアント開発ガイド](docs/guides/20261221_mobileproxy-client_integration.md) |
| PC の起動時に自動で始める | [サービスとして動かす](docs/guides/20261221_mobileproxy-server_running-as-a-service.md) |
| 実機での測定結果 | [docs/measurements/](docs/measurements/) |
| 使用ライブラリの安全性の確認 | [確認結果](docs/public-sources/20261221_mobileproxy-implementation_dependencies-and-adb.md) |
| 類似プロジェクト 56 件の調査 | [まとめ](docs/public-sources/20261220_mobileproxy-survey_overview.md) |

## 開発

| ディレクトリ | 内容 |
|---|---|
| `server/` | mpxd(Rust)。プロキシ、管理 API、IP 変更の制御 |
| `agent/` | スマホ側で動くプログラム(Kotlin) |
| `scripts/` | 測定用のスクリプトと結果 |
| `docs/` | 設計書、ガイド、測定結果、調査資料 |

```sh
cd server
cargo test --locked                                              # スマホがなくても実行できる
cargo clippy --locked --all-targets
```

実機での E2E テスト(実行中、モバイル回線が何度も切れる):

```sh
python -I scripts/mpxd-end-to-end.py <mpxd> <adb> agent/out/agent.jar <シリアル番号> basic rotate crash
```

## 謝辞

アプリをインストールせずに Android の機能を呼び出す方法は、[scrcpy](https://github.com/Genymobile/scrcpy) を参考にした。

## コントリビュート

不具合の報告や質問は Issue へ。ログを貼るときは、認証情報、シリアル番号、IP アドレスを消すこと。

Pull Request を送る前に、Issue で相談してほしい。対象範囲は [AGENTS.md](AGENTS.md) の「リポジトリの責務」を参照。

## ライセンス

[MIT](LICENSE) © 2026 youseiushida
