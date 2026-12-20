# 参考 OSS の調査

コードを読んだだけで、ビルドも実行もしていない。ライブラリとして採用したものは無い。

## 挙げられた 5 つ: モバイルプロキシとは無関係

| リポジトリ（読んだコミット） | 中身 | ライセンス |
|---|---|---|
| [waruhachi/ProjectX](https://github.com/waruhachi/ProjectX) `df228f3` | iOS 脱獄環境の端末情報・位置の偽装アプリ | GPL-3.0 |
| [mun0602/AppBox](https://github.com/mun0602/AppBox) `d3a3b2b` | LiveContainer の派生。iOS アプリに偽の端末情報を見せる | AGPL-3.0 |
| [Tonyk7/MGSpoof](https://github.com/Tonyk7/MGSpoof) `b9b62ef` | iOS の `MGCopyAnswer` の偽装（2020 年で更新停止） | MIT |
| [regulad/GeoShim](https://github.com/regulad/GeoShim) `199c6f5` | iOS の `locationd` をフックする位置の偽装 | AGPL-3.0 |
| [regulad/VPNHide](https://github.com/regulad/VPNHide) `291826c` | iOS アプリから VPN のインターフェースを隠す | AGPL-3.0 |

Android のコードも、回線の張り直し・プロキシの中継も無い。

### 設計の参考になる点

- GeoShim は、設定ファイルの値を表示するのではなく、動いている側に問い合わせ、適用中の値の指紋を設定と照合する（`GSCommon.h` 27-50 行付近、`cli/main.m` の `pingDaemon`・`statusSnapshot`）。「設定した」と「適用されている」を分ける考え方は使える。
- 反面教師: ProjectX の IP 監視は、30〜300 秒の間で伸び縮みする間隔のポーリング（`IPMonitorService.m` 235-283 行）。

### 安全性: ProjectX は入れない

- 端末の UUID とシリアルを `hydra.weaponx.us` へ送る（送信先 `APIManager.m` 48 行、定期送信 400 行と 454-474 行）。
- 送信の本文をそのままログに出す。アカウント登録の要求では本文にメールアドレスとパスワードが入る（`APIManager.m` 1282-1336 行）。
- ホスト名に `hydra` か `weaponx.us` を含む相手の証明書を、検証せずに受け入れる（`APIManager.m` 2877-2895 行）。
- ソースとの一致を確かめられないビルド済みの deb と dylib が入っている（`packages/`、`libAppDataCleaner.dylib`）。

ほかの 4 つは、通信先の URL・外部コマンドの実行・同梱バイナリを検索しただけで、全行は監査していない。

## 追加で見つけたもの

モバイルプロキシの実装は `docs/public-sources/20261220_mobileproxy-design_github-mobile-proxy-survey.md` に分けた。

| リポジトリ（読んだコミット） | 使える点・使えない点 |
|---|---|
| [Genymobile/scrcpy](https://github.com/Genymobile/scrcpy) `3d624f8`（Apache-2.0） | **一番近い土台。** APK を入れず `app_process` で shell 権限の JVM プロセスを起動する（`doc/develop.md` 65-116 行）。shell としてシステム API を呼ぶ方法は `FakeContext.java`・`Workarounds.java` |
| [Genymobile/gnirehtet](https://github.com/Genymobile/gnirehtet) `1eb2e58`（Apache-2.0） | adb 越しの Rust の中継（`relay-rust/`）。向きは逆（端末が PC の回線を使う）。mio 0.6 など依存が古い |
| [nth-zik/cb-pro-proxy](https://github.com/nth-zik/cb-pro-proxy) `7c06064`（MIT） | 端末をプロキシに「つなぐ」側。固定の待ち時間が多い（`VPNConnectionService.kt` 331・617-627 行など） |
| [proxidize/proxidize-android](https://github.com/proxidize/proxidize-android) `54c6e0a` | 商用利用不可。中継の本体が `app/libs/connlib.aar`（ビルド済み）で、使わない |
