# GitHub のモバイルプロキシ実装の調査

> 最初の浅い調査。新しいまとめは [56 件の調査まとめ](20261220_mobileproxy-survey_overview.md)。食い違う所は新しい方が正しい。

2026-12-20 に、GitHub の検索（ブラウザと API、英語中心の約 40 語句）とトピックのページで探した。検索の一部は取得件数の上限と出力の切り詰めがあり、網羅ではない。
コードは要所を読んだだけで、ビルドも実行もしていない。★と更新日は調査日のもの。業者の宣伝・SDK・空のリポジトリは除いた。

以前の調査の成果（2026-10-20、未公開）は、`5G-Proxy-Pro` のフォークを端末側、PC 側は未実装、という構成だった。

## 近いもの

| リポジトリ（読んだコミット） | 構成 | IP の変更方法 | ライセンス |
|---|---|---|---|
| [tokyoxpa3/5G-Proxy-Pro](https://github.com/tokyoxpa3/5G-Proxy-Pro) ★110（フォークの `5013c50`） | 端末の APK。Kotlin + C（epoll）の SOCKS5、TCP/UDP | 無し | MIT |
| [my4playstation/mobile-proxy-farm](https://github.com/my4playstation/mobile-proxy-farm) ★0 `d0e3c7d` | Linux 1 台に複数の Android。USB テザリング、Python | adb で機内モード | MIT |
| [naufalmng/opa-lte2proxy](https://github.com/naufalmng/opa-lte2proxy) ★0 `b9c69ea` | Rust の SOCKS5。LTE の USB ドングル 1 台 | adb で機内モード | GPL-3.0 |
| [ujanchakraborty/phone-ip-rotator](https://github.com/ujanchakraborty/phone-ip-rotator) ★0 `c622e76` | Windows に 2〜3 台。PC 全体の経路を切り替える。PowerShell | データの切り替え、だめなら機内モード | MIT |
| [nibbl4/proxcell](https://github.com/nibbl4/proxcell) ★2 `7cb0d6e` | 端末の APK。Kotlin、スレッド 1 本の中継 | 無し | MIT |
| [linusxiong/CellularProxy](https://github.com/linusxiong/CellularProxy) ★0 `7b86ad7` | 端末の APK。再接続を状態機械で管理 | root でデータ／機内モード | **記載なし**（流用不可） |
| [ghaylansaada/proxari](https://github.com/ghaylansaada/proxari) ★0 `b03b474` | 端末の APK。VPS へ SSH の逆トンネル | Shizuku でデータ | Apache-2.0 |
| [tohfaakib/mobile-proxy-daemon](https://github.com/tohfaakib/mobile-proxy-daemon) ★7 `d5ef61d` | Raspberry Pi に複数の Huawei モデム。Go + HAProxy + 3proxy | モデムの再起動 | MIT |

ほかに、端末側だけのもの: [Nanako0129/SocksBypass](https://github.com/Nanako0129/SocksBypass) ★88、[heiher/socks5](https://github.com/heiher/socks5) ★52、[hect0x7/android-proxy-server](https://github.com/hect0x7/android-proxy-server) ★14、[stepanic/mobile-phone-proxy](https://github.com/stepanic/mobile-phone-proxy) ★6、[spencerharmon/socks-tether](https://github.com/spencerharmon/socks-tether)。
セルラーモジュール用: [openvohive/openvohive](https://github.com/openvohive/openvohive) ★32（Quectel。コードは未読）。

## 設計の参考になる知見

| 記号 | 知見 | 根拠 |
|---|---|---|
| F1 | モバイル回線は `requestNetwork` で**要求し続ける**。受け身の監視だけだと、Wi-Fi が既定の端末ではネットワークが回収される。作者の実測で 5 分に 16 回の再作成、163 接続の切断 | 5G-Proxy-Pro `CellularNetworkManager.kt` 153-159 行。proxcell `CellularBinder.kt` 89-91 行も同じ |
| F2 | 切断してすぐ再接続すると、**同じ IP が返ることがある**。切っておく時間を、失敗のたびに延ばす実装が 3 つ（0.5→1→4 秒、3 秒ずつ延長、倍率で延長） | mobile-proxy-farm `rotation.py` 1-6 行・`config.py` 37-38 行、phone-ip-rotator `rotate-ip.ps1` 299-301 行付近、proxari `IpRotationCoordinator.kt` の冒頭の説明 |
| F3 | データの切り替えだけでは IP が変わらない端末がある（デュアル SIM など）。機内モードへ切り替えて対処 | phone-ip-rotator `rotate-ip.ps1` 285・295-299 行 |
| F4 | 機内モードから戻った直後は、つながった後にもう一度再接続することが多い | 同 304-306 行付近 |
| F5 | 同じ事業者の 2 台が、同時に同じ IP になることがある | 同 198・293-301 行 |
| F6 | ネットワークが失われても、バインドしたソケットには RST が来ない。**自分で閉じないと**カーネルの期限まで固まる | proxcell `CellularBinder.kt` の `onLost` |
| F7 | 常時接続の VPN があると `bindSocket` が `EPERM` で失敗する。既定の経路へフォールバックすると自宅の回線から出うる | 5G-Proxy-Pro `NetworkHealthClassifier.kt` 24-25 行、mobile-phone-proxy `HttpProxyHandler.kt` 79-85 行 |
| F8 | Java NIO の `SocketChannel` も `bindSocket(channel.socket())` でモバイル回線にバインドできる（作者が実測）。1 接続 2 スレッドの旧版は、51 接続で 91 スレッドだった | proxcell `CellularBinder.kt` の `bindChannel`、`NioProxyServer.kt` 34-41 行 |
| F9 | 作業中は IP を変えさせない「ロック」と、最近使った IP の履歴がある | mobile-proxy-farm `farm.py` 131-146 行、README |

## 使わない理由・注意

- **5G-Proxy-Pro**: 端末側だけ。生存確認は 5〜15 秒ごとのポーリング（`Socks5ProxyService.kt` 427・478・504 行）。`api.ipify.org`・`www.google.com`・`connectivitycheck.gstatic.com` などへ通信する。認証は既定で無し。
- **mobile-proxy-farm**: README の比較では、同種のものに無い機能が揃う。ただし公開コードは**モックの端末でしか試していない**と明記（`CHANGELOG.md`）。再接続は固定時間の待機と 0.5 秒ごとのポーリング。USB テザリングが前提で、この機能は Linux 専用。
- **opa-lte2proxy**: Rust だが 1 台専用。機内モードは設定値の書き換えとブロードキャスト、2.5 秒の固定時間の待機（`modem.rs`）。成否を**端末内の IP** で判定し、外側の IP を見ない。名前解決は PC 側で行うので、宛先が自宅の DNS に出る（`socks5.rs` 216 行）。README の導入方法は `curl | sudo bash`。
- **proxidize-android**: 非商用限定。中継の本体がビルド済み。

## 結論

「Rust の制御 + 複数の Android + イベントだけで進む再接続」を備えたものは、見つけた範囲には無い。部品と経験則は揃っている。
