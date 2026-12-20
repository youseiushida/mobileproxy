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

- **スマホにアプリを入れない。root も要らない。** `adb` で小さなプログラムを送り、その場で動かす。
- **自宅の回線に漏らさない。** 名前の解決も含めてモバイル回線だけを使い、使えなければ断る。別の回線にも勝手に替えない。
- **IP が変わったことを、外から見て確かめる。** 変える方法と切っておく時間は、回線ごとに試して覚える。通信会社を前提にしない。
- **落ちてもスマホを元に戻す。** IP を変えている途中で mpxd を強制終了しても、スマホが自分で機内モードを解除する。

## 状態

個人で開発中。**スマホ 1 台では、ひととおり動くことを確かめてある**([記録](docs/measurements/20261221_mobileproxy-implementation_end-to-end.md))。

| | 確かめた | まだ確かめていない |
|---|---|---|
| スマホ | Pixel 8a(Android 16) | ほかの機種 |
| 回線 | povo(LTE) | ほかの通信会社、5G |
| サーバー | Windows 11。Linux は Docker の中で、USB を直接つながずに | Linux に USB を直接つないだ場合 |
| 使い方 | 100 本の同時接続、IP の変更の繰り返し | 2 台以上の同時使用、何日も続けた運転、通信中に USB ケーブルを抜いた場合 |

対応していないもの: UDP(HTTP/3 など)、1 台での複数回線、iPhone、USB モデム。

## 目次

- [必要なもの](#必要なもの)
- [インストール](#インストール)
- [使い方](#使い方)
- [安全に使うために](#安全に使うために)
- [文書](#文書)
- [開発](#開発)
- [謝辞](#謝辞)
- [コントリビュート](#コントリビュート)
- [ライセンス](#ライセンス)

## 必要なもの

動かすとき:

- Android 12 以上のスマホと、データ通信のできる USB ケーブル
- `adb`(Google の Android SDK Platform-Tools)

| OS | `adb` の入れ方 |
|---|---|
| Windows | `winget install Google.PlatformTools`。その後、ターミナルを開き直す |
| Debian / Ubuntu | `sudo apt install adb` と `sudo usermod -aG plugdev $USER`。その後、ログインし直す |

ビルドするとき(配布物はまだ無い):

- Rust 1.98 以上
- JDK 17、[Kotlin 2.5.0](https://github.com/JetBrains/kotlin/releases/tag/v2.5.0) の `kotlin-compiler-2.5.0.zip` を展開したもの
- Android SDK の `platforms;android-36` と `build-tools;36.1.0`
- Windows では Git Bash(`build.sh` を動かすため)

## インストール

### 1. ビルドする

```sh
bash agent/build.sh <展開した kotlinc のフォルダ> <Android SDK のフォルダ>   # スマホ側。agent/out/agent.jar ができる
cd server
cargo build --release --locked                                           # PC 側。target/release/mpxd ができる
```

### 2. スマホをつなぐ

1. 「設定 → デバイス情報 → ビルド番号」を 7 回押し、開発者向けオプションを出す。
2. 開発者向けオプションで「USB デバッグ」をオンにし、PC につなぐ。

### 3. 設定する

```sh
cp config.example.toml config.toml
cp credentials.example.toml credentials.toml    # 見本の値は公開されている。必ず変える
target/release/mpxd --check config.toml
```

`--check` は、足りないものと直し方を表示する。つないだスマホの番号も表示するので、`config.toml` の `serial` に書く。

```
OK  adb: ポート 5037 で動いている
NG  スマホ pixel8a: 見つからない(absent)
      → USB でつなぎ、スマホの開発者向けオプションで「USB デバッグ」をオンにする。…
--  設定に無い端末: 0123456789ABCD  Pixel 8a
      → 使うなら、[[phone]] の serial にこの番号を書く
```

設定の項目の意味は [`config.example.toml`](server/config.example.toml) に書いてある。

### 4. 動かす

```sh
target/release/mpxd config.toml
```

止めるときは Ctrl-C。常に動かす方法は[常駐のさせ方](docs/guides/20261221_mobileproxy-server_running-as-a-service.md)を参照。

## 使い方

### プロキシ

使う回線は、ユーザー名に書く。形は `<利用者>-line-<回線>`。

```sh
curl -x http://127.0.0.1:8080    -U 'alice-line-povo:<パスワード>' https://example.com/
curl -x socks5h://127.0.0.1:1080 -U 'alice-line-povo:<パスワード>' https://example.com/
```

スマホを増やすには、`config.toml` に `[[phone]]` と `[[line]]` を 1 組足す。プロキシリストは、回線ごとに 1 行になる。

```
http://alice-line-povo1:<パスワード>@<サーバー>:8080
http://alice-line-povo2:<パスワード>@<サーバー>:8080
```

1 台のスマホが同時に持つ IP は 1 組(IPv4 と IPv6)。同じ回線を使うクライアントは同じ IP を共有し、IP を変えると全員の接続が切れる。

断られた理由は、返事の `X-Mproxy-Error` にある。

### 管理 API

```sh
AUTH='Authorization: Bearer <api_token>'
curl -H "$AUTH" http://127.0.0.1:8081/lines                                 # 状態と今の IP
curl -H "$AUTH" -X POST http://127.0.0.1:8081/lines/povo/rotate             # IP を変える
curl -H "$AUTH" -X PUT -d false http://127.0.0.1:8081/lines/povo/enabled    # 使わない(true で戻す)
curl -H "$AUTH" 'http://127.0.0.1:8081/events?after=0'                      # 出来事の一覧
curl -H "$AUTH" -N -H 'Accept: text/event-stream' http://127.0.0.1:8081/events   # 出来事を受け取り続ける
```

`rotate` は受け付けた時点で返事をする。結果は、出来事 `rotation_finished` の `result`(`changed`、`unchanged`、`failed`)で分かる。

断る理由の一覧、IP を変える正しい手順、複数のクライアントでの注意は、[使う側のソフトウェアを作る人への説明](docs/guides/20261221_mobileproxy-client_integration.md)にまとめてある。LLM に作らせるときも、これを渡せばよい。

## 安全に使うために

- **プロキシの窓口は暗号化されない。** 見本の設定では、この PC からしか使えない。ほかの機械から使うなら、VPN など信頼できる網の中だけで待ち受けること。インターネットに直接公開しない。
- 管理 API は、ループバック以外で待ち受けるなら TLS の設定が必須。無ければ起動しない。
- `credentials.toml` と `config.toml` は git の対象から外してある。
- IP の確認には、設定に書いた外部のサービスを使う。見本のものは第三者のサービスなので、できれば自分で用意したものに替える。
- USB デバッグを許可した PC は、スマホを広く操作できる。普段使いのスマホではなく、専用のスマホを勧める。
- 使う回線と接続先の利用規約は、自分で確かめること。

## 文書

| 知りたいこと | 文書 |
|---|---|
| このリポジトリに何を入れ、何を入れないか | [AGENTS.md](AGENTS.md) |
| 仕組みと、そうした理由 | [設計](docs/designs/20261220_mobileproxy-design_architecture.md) |
| 使う側のソフトウェアの作り方 | [説明](docs/guides/20261221_mobileproxy-client_integration.md) |
| 常駐のさせ方 | [説明](docs/guides/20261221_mobileproxy-server_running-as-a-service.md) |
| 実機で測った結果 | [docs/measurements/](docs/measurements/) |
| 使っているライブラリの安全確認 | [記録](docs/public-sources/20261221_mobileproxy-implementation_dependencies-and-adb.md) |
| ほかの実装 56 件の調査 | [まとめ](docs/public-sources/20261220_mobileproxy-survey_overview.md) |

## 開発

| 場所 | 中身 |
|---|---|
| `server/` | mpxd。Rust。判断はすべてここで行う |
| `agent/` | スマホ側。Kotlin。OS の通知の報告と、指示の実行と、中継だけを行う |
| `scripts/` | 実測用のスクリプトと結果 |
| `docs/` | 設計、実測、調査 |

```sh
cd server
cargo test --locked                                              # スマホは要らない
cargo clippy --locked --all-targets
```

本物のスマホで通して確かめる(回線が何度も切れる):

```sh
python -I scripts/mpxd-end-to-end.py <mpxd> <adb> agent/out/agent.jar <端末の番号> basic rotate crash
```

## 謝辞

アプリを入れずに shell 権限で OS の機能を呼ぶ方法は、[scrcpy](https://github.com/Genymobile/scrcpy) から学んだ。

## コントリビュート

不具合の報告や質問は Issue へ。認証情報、端末の番号、自分の IP アドレスは消してから貼ること。

変更を提案するときは、先に Issue で相談してほしい。入れるかどうかは、[AGENTS.md](AGENTS.md) の「リポジトリの責務」で判断する。

## ライセンス

まだ決めていない(UNLICENSED)。決まるまで、複製・改変・再配布は許可していない。
