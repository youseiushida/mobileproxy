# D. 端末側だけの小さなプロキシ

調査日: 2026-12-20。対象は 10 件。どれもソースを読んだだけで、ビルドも実行もしていない。
根拠は `ファイル:行`(各リポジトリのルートから)。「推測」「コードの読み」と書いたものは実機で確かめていない。
どの複製も履歴は 1 コミットだけなので、過去の変更の経緯は文書とコメントから収集した。

## まとめ

- 固定の中心はどれも同じ。`requestNetwork(CELLULAR + INTERNET)` で `Network` をもらい、ソケットと名前解決をその `Network` で行う。違いは、**失敗したときとネットワークが変わったときの扱い**に出る。
- 固定できないときに既定の経路へフォールバックするものが 2 件ある(stepanic、tetherless)。初めから固定しないものが 3 件ある(hect0x7、proxidize とその複製)。Wi-Fi がオンなら、どれも自宅回線から出うる。
- ネットワークが変わったときに中継中のソケットを自分から閉じるのは 3 件(cellular-proxy-bridge、MobileProxy、LTE_Proxy)。残りは相手の切断や期限を待つ。
- IP を変える機能が実際にコードにあるのは stepanic の iOS 版だけ。Android でモバイル IP を変えるコードは 1 件も無い。
- USB(adb forward)での接続を説明しているものは無い。接続元の制限や待ち受けアドレスのせいで、そのままでは adb forward で使えないものが 4 件ある(下の表)。

### モバイル回線への固定の比較

| プロジェクト | ソケットの固定 | 名前解決 | 固定できないとき | ネットワークが変わったとき、中継中のソケット |
|---|---|---|---|---|
| SocksBypass (Android) | TCP は `socketFactory`、UDP は `bindSocket` | `network.getAllByName` | 拒否する | 閉じない(UDP は受信エラーで閉じる) |
| stepanic (Android) | `bindSocket` | 固定できたときだけモバイル | **既定の経路へフォールバックする**(ログあり) | 閉じない |
| tetherless | `bindSocket` | モバイル。ネットワークが無ければ既定 | **エラーを出さずに既定の経路へフォールバックする** | 閉じない |
| cellular-proxy-bridge | `getSocketFactory` | `route.getAllByName` | 拒否する(503) | **前のネットワークのものを全部閉じる** |
| CellSocks-Gateway | `bindSocket` | モバイル。60 秒キャッシュ | 拒否する | 閉じない(無通信 10 分で回収) |
| LTE_Proxy | `socketFactory` | `network.getAllByName` | 拒否する | **喪失時に全部閉じる**(設定、既定で有効) |
| android-proxy-server | **固定なし** | 既定 | (既定の経路だけを使う) | 何もしない |
| MobileProxy | `bindSocket` | `network.getAllByName` | 拒否する。待ち受けも閉じる | **サーバーごと再作成して全部閉じる** |
| proxidize-android / 複製 | **固定なし** | 既定(frp 任せ。推測) | (既定の経路だけを使う) | 自前の処理なし |

「使ってよいネットワークか」の判定にも差がある。

- 多くは `onAvailable` が来たらすぐ使う。
- cellular-proxy-bridge は INTERNET、NOT_SUSPENDED、ブロックされていないこと、の 3 つが揃うまで使わない(`NetworkMonitor.java`:108-133, 271-276)。
- MobileProxy は `onLinkPropertiesChanged` で初めて使う(`ProxyService.kt`:107-115)。
- LTE_Proxy は起動時だけ icanhazip.com へ実際に出てみて、失敗なら起動しない(`ProxyForegroundService.kt`:213-228)。
- SIM を指定できるのは CellSocks だけ(`CellularNetworkManager.kt`:86-91)。

### PC との接続、待ち受け、省電力の比較

「adb forward」の列は、端末側でループバックから接続が来るという adb の一般的な動きを前提にした、コードの読み。試してはいない。

| プロジェクト | PC との接続 | adb forward でそのまま使えるか | 認証の既定 | WakeLock / WifiLock | 前景サービスの種類 |
|---|---|---|---|---|---|
| SocksBypass | 端末のホットスポット | ループバックで待ち受ければ可 | なし(固定) | なし / なし | connectedDevice |
| stepanic | 同じ Wi-Fi、Tailscale | 可(0.0.0.0) | なし | あり / なし | dataSync |
| tetherless | 端末のホットスポット | **不可**(接続元の制限が lo を除く) | なし | あり / なし | specialUse |
| cellular-proxy-bridge | 家の Wi-Fi(仮接続) | **不可**(Wi-Fi の IP だけで待ち受け) | 必須 | なし / なし | connectedDevice |
| CellSocks-Gateway | 家の LAN | 可(0.0.0.0) | なし | あり / HIGH_PERF | specialUse |
| LTE_Proxy | 家の Wi-Fi | 可。ただし Wi-Fi の IP が無いと起動しない | なし | なし / なし | dataSync |
| android-proxy-server | 家の LAN | **不可**(ループバックからの接続を拒否) | なし(固定) | あり / なし | specialUse |
| MobileProxy | 家の Wi-Fi、Ethernet | **不可**(LAN の IP だけで待ち受け) | 必須 | あり / HIGH_PERF | specialUse |
| proxidize-android | 外部の frp サーバー経由 | 対象外 | 4 文字の乱数 | あり / なし | 種類の指定なし(targetSdk 32) |

### Android のバージョンによる落とし穴(公式文書で確認)

- **dataSync は常駐に向かない。** targetSdk 35 以上のアプリの dataSync サービスは、背面では 24 時間に合計 6 時間まで。超えると `Service.onTimeout()` が呼ばれ、すぐ止めなければ例外になる。利用者がアプリを前面に出すとカウントがリセットされる(https://developer.android.com/develop/background-work/services/fgs/timeout)。該当するのは stepanic(targetSdk 35)と LTE_Proxy(targetSdk 36)。どちらのコードにも `onTimeout` は無い。この文書が時間制限の対象に挙げるのは dataSync と mediaProcessing で、specialUse と connectedDevice は挙がっていない。
- **`WIFI_MODE_FULL_HIGH_PERF` は Android 14(API 34)以降、`LOW_LATENCY` に置き換わる。** LOW_LATENCY が効くのは、画面がオンでアプリが前面のときだけ(https://developer.android.com/reference/android/net/wifi/WifiManager)。CellSocks と MobileProxy の WifiLock は、Android 14 以降では画面オフのときに効かないことになる。

### 端末・メーカー・環境ごとの不具合の記録

| 対象 | 内容 | 根拠 |
|---|---|---|
| ホットスポットが `wlan0` に乗る機種 | IF 名だけではホットスポットを見分けられない。`isWifiApEnabled` の反射呼び出しなどを併用 | SocksBypass `LocalEndpointScanner.kt`:20-22, 103-132 |
| 仕事用プロファイル | 通知の許可が別。通知が無効なら開始を拒む | SocksBypass `ProxyForegroundService.kt`:67-84 |
| 通知の重要度 LOW | 常駐の通知を見落とすので DEFAULT に上げた | SocksBypass `docs/android/device-verification.md`:85-90, 109 |
| 常時接続の VPN(Tailscale など) | `bindSocket` が EPERM で失敗する | stepanic `HttpProxyHandler.kt`:80-84 |
| Android 12 以降の子プロセス | アプリから sing-box を子プロセスで動かすと phantom process killer に強制終了される | tetherless `docs/how-it-works.md`:23 |
| MIUI / EMUI | 電池の制限なしと自動起動を手動で許可する必要がある | CellSocks `README.md`:130-144 |
| iPhone(iOS) | 約 15 分で待ち受けが止まる。アプリから機内モードを操作できない | stepanic `README.md`:218-224 |
| ルーターの AP 分離 | Wi-Fi の端末どうしが通信できず、プロキシに届かない | LTE_Proxy `README.md`:66-67, 170 |
| ルーターが IPv6 を配る LAN | 端末の他のアプリが Wi-Fi 側から出る。アプリが警告を出す | MobileProxy `ProxyService.kt`:260-284 |

Pixel 固有の不具合の記録は、読んだ範囲には無かった。

---

## プロジェクト別

### Nanako0129/SocksBypass
端末のホットスポットに入った PC へ SOCKS5 を出すアプリ。Android 版はモバイル回線へ固定する。固定と中継の構成が丁寧で、テストも多い。

- 基本: https://github.com/Nanako0129/SocksBypass 、`e2d3457`(2026-11-10)、Kotlin(Android)と Swift(iOS)、MIT。nneonneo/socks5-ios の派生(`README.md`:314-317)
- 構成: 端末だけ。PC は `<ホットスポットの IP>:9876` へ接続する。iOS を USB で使うときは go-ios の `ios forward`(`README.md`:128)。iOS 版は端末の既定経路を使い、固定しない(`README.md`:6-9)
- IP の変更方法: 無し
- モバイル回線への固定: `android/app/src/main/kotlin/com/nanako/socksbypass/network/CellularNetworkController.kt`
  - `requestNetwork`(:61-69)。`onLost` は、今使っている `Network` と同じときだけ参照を消す(:44-50)
  - 名前解決は `network.getAllByName`(:88-91)、TCP は `socketFactory`(:93-96)、UDP は `bindSocket`(:98-111)
  - ネットワークが無ければ例外にして拒否する。VALIDATED は表示にだけ使う(:113-117)
- 中継の構成(`android/socks-core/src/main/kotlin/com/nanako/socksbypass/core/`)
  - 1 接続に 3 スレッド(`TcpRelaySession.kt`:68, 333, 356)、64 KiB のバッファ 2 本(:393)。片側だけの終了(half-close)に対応
  - 最大 64 接続。256 から下げた(`Socks5Server.kt`:253-254)
  - UDP に対応。返信は、送ったことのある宛先からだけ受け取る(`UdpAssociation.kt`:176-179)
- ネットワークが変わったとき: `onLost` では表示を変えるだけで、TCP は閉じない(`ProxyForegroundService.kt`:98-103)。中継の読み取り期限は既定 0(無期限)なので、無通信の接続が残りうる(`TcpRelaySession.kt`:26, 175-176)
- ハードコードされた値: ハンドシェイクは 1 回 30 秒、全体 60 秒(`TcpRelaySession.kt`:84-97, 469-470)。接続 10 秒(:25)。DNS は 4 スレッドと待ち 64(`UdpAssociation.kt`:532-540)
- テスト・実測:
  - 「ネットワークが無いとき既定のソケットを開かない」(`TcpConnectRelayTest.kt`:69-96)、「DNS が既定の経路を通らない」(`DestinationPolicyAndDnsPathTest.kt`:63-148)、200 回の停止と開始(`TcpConnectRelayTest.kt`:248-274)
  - Galaxy Z Fold7 で、家の Wi-Fi につないだままモバイルから出ることを確認(`docs/android/device-verification.md`:117-137)。ただし同じ文書の :11-15 と `README.md`:163 は「未証明」のままで、食い違っている
- 安全性: 認証なし(`README.md`:30-36)。待ち受けは私設 IPv4 かループバックだけで、0.0.0.0 は拒む(`Socks5Server.kt`:66-89)。配布 APK は debug 署名
- 自作の参考になる点
  - 参考になる点: 待ち受けに世代番号を付け、古い accept スレッドが新しい待ち受けを壊さないようにする(`Socks5Server.kt`:103, 126-127, 209-236)。ハンドシェイクに全体の期限を付け、1 バイトずつ送る攻撃を防ぐ
  - 参考になる点: 上の 2 つのテスト。「漏れないこと」を機械で確かめている
  - 避けること: 画面は停止なのに中継が動いていた不具合があった(`ProxyForegroundService.kt`:113-128)。表示と実体は 1 か所から決める
  - 注意: 宛先の拒否に NAT64(64:ff9b::/96)が入っている(`DestinationPolicy.kt`:22-126)。IPv6 だけのモバイル回線では、正当な宛先まで拒むおそれがある(推測)
- 読んだ範囲: Android のネットワーク、中継、サービス、主なテスト、文書。読んでいないのは画面、`UdpAssociationTest`、iOS の `UdpAssociation.swift` と `NetworkTCPRelay.swift` の 421 行以降、Bench、CI

### stepanic/mobile-phone-proxy
iPhone と Android を HTTP プロキシにする個人用の仕組み。**機内モードの長さと IP の変化を計測した記録**に価値がある。

- 基本: https://github.com/stepanic/mobile-phone-proxy 、`23b009f`(2026-10-01)、Swift / Kotlin / Go / TypeScript で約 7,000 行、MIT
- 構成: 端末が 0.0.0.0:8888 で待つ。PC は同じ Wi-Fi か Tailscale から接続する。IP を変える指令だけ Cloudflare Worker で中継する
- IP の変更方法(iOS だけ)
  - ショートカットで機内モードを入れ切りする。起動は署名つき iMessage か Worker 経由。同時に 1 件だけで、重なれば 409(`relay/src/index.ts`:37-41, 139-158)
  - 実測(`docs/2026-10-01-ios-ip-rotation.md`:12, 30-46。クロアチアの Telemach、iPhone 15 Pro)

    | 機内モードの長さ | 結果 |
    |---|---|
    | 20、32、61、61 秒 | 4 回とも同じ IP |
    | 約 64 秒、77 秒超、91 秒 × 5 | 7 回とも新しい IP |

  - 採用値は 91 秒。全体で約 97 秒。短い切断だと事業者が同じ PDP セッションを返す、と作者は見ている(:26-28)。公開 IP が変わると端末の私設 IP も変わった(:26-27)
  - 成否の判定は `macos/rotate-ip.sh`。3 秒ごとにプロキシ越しで公開 IP を問い合わせる(:62, 194-238)。2 回続けて失敗したら「落ちた」とみなす(:201-206)。300 秒で諦める(:40)。終了コードで新しい IP / 同じ IP / 拒否 / 復帰せずを分ける(:34)。同じ IP だったときの再試行は無し
  - Android 版は計画だけ。Shizuku から `cmd connectivity airplane-mode` を打つ案で、未検証(`docs/2026-10-01-ios-ip-rotation.md`:210-212)
- モバイル回線への固定: `android/app/src/main/java/com/stepanic/mobilephoneproxy/HttpProxyHandler.kt`:74-110。ネットワークが無いか `bindSocket` が失敗すると**既定の経路で続ける**。Wi-Fi がオンなら自宅回線から出る。iOS も同じ(`HTTPProxyHandler.swift`:239-253)。README にも書いてある(:47-56, 227-230)
- 中継の構成: スレッド数は上限なし。32 KiB のバッファ(`HttpProxyHandler.kt`:138)。ハンドシェイクも中継も読み取り期限なし(:27)。下りが終わった後、上りを 2 秒だけ待つ(:129)
- 復帰(中継への接続): 25 秒ごとの ping、70 秒応答なしで再接続(`RelayClient.swift`:116-131)。待機時間は 2〜15 秒(:145-146)。**新しいモバイル IP を見たら待たずにすぐ再接続する**(:53-60)。ただしきっかけは 5 秒ごとの確認(`ProxyServer.swift`:82-84)
- 安全性: 認証なしで全 IF に待ち受ける。iOS の `/__rotate` と `/__log` も認証なし(`ProxyServer.swift`:173-182)。中継の既定の URL は作者の Worker(`macos/rotate-ip.sh`:44)
- 自作の参考になる点
  - 参考になる点: 切断の長さを変えて境目を計測し、その上に余裕を加えて値を決めたこと。povo でも同じ測定が必要(64 秒という値は事業者ごとに違うはず。推測)
  - 参考になる点: 端末の私設 IP の変化を、公開 IP が変わった手がかりに使えること。外部に問い合わせずに端末内のイベントで分かる(povo で成り立つかは未確認)
  - 避けること: 固定に失敗したときの逃がし。dataSync での常駐
  - 作者の失敗: 自分自身へ戻るループ(`docs/2026-10-01-ios-ip-rotation.md`:113-114)。公開ポートの取り違えで、他人の CRM が 1〜2 分公開された(:119-121)
- 読んだ範囲: Android の中継とサービス、iOS の中継・固定・Worker 接続、`rotate-ip.sh`、docs。読んでいないのは両方の画面、iOS の補助クラス、Windows 版の README

### seeeeeeong/tetherless
PC 側の sing-box(TUN)と端末の SOCKS5 で、テザリングを使わずに PC の全通信をモバイルへ流す。速度の知見が多い。

- 基本: https://github.com/seeeeeeong/tetherless 、`5ac3373`(2026-12-17)、v0.6.1、Kotlin と bash で約 4,700 行、Apache-2.0
- 構成: PC の sing-box → 端末のホットスポット → 端末の SOCKS5(1080)→ モバイル。制御は隣のポート
- モバイル回線への固定: `app/src/main/kotlin/io/github/seeeeeeong/tetherless/app/network/CellularNetwork.kt`
  - ネットワークが無いと、名前解決は既定の経路で行う(:50)。`bind` は何もせず、失敗も握りつぶす(:52-58)
  - 文書は「Wi-Fi につないでいてもモバイルから出る」と書く(`docs/how-it-works.md`:31)。ネットワークを得る前、失ったとき、`bind` に失敗したときは成り立たない。**ログも残らない**
- 中継の構成: 1 接続に 2 スレッド、64 KiB。両方向で 1 つの無通信時計を使い、5 分で閉じる。片方向だけ流れる接続を切らないためのテストがある(`TimeoutsTest.kt`:44-55)。IPv4 だけ。UDP はソケットを 2 本に分ける(1 本だと応答がモバイルへ出る。`docs/how-it-works.md`:32)
- 復帰・省電力: WakeLock、電池の最適化の除外、START_STICKY。中継のスレッドを前景の優先度にする(`ForegroundThreadFactory.kt`:13-15)。ホットスポットが 5 分無ければ自動で止まる。確認は 30 秒ごと(`ProxySession.kt`:42, 53-66)
- 実測(`docs/how-it-works.md`:54-61): Galaxy Z Fold8、韓国の 5G、5 GHz のホットスポット。SOCKS を直接使って 1 本 100〜138 Mbps、4 本 196〜345 Mbps
- 安全性: 認証なし。`README.md`:52 は「ホットスポットの端末だけ」と書くが、実際は lo・rmnet・tun など以外の全 IF のサブネットを許す(`HotspotClientPolicy.kt`:31-36、`LocalInterfaces.kt`:6)。普通の Wi-Fi につないでいれば、その LAN からも使える。PC 側の CLI は sudo で DNS、経路、PAM の設定まで変える(`cli/tetherless`:170-198, 453-462)
- 自作の参考になる点
  - 参考になる点(速度。`docs/how-it-works.md`:46-50): 受信・送信バッファを自分で設定すると自動調整が切れて遅くなる。応答は 1 回の書き込みで返す。TCP_NODELAY を使う。認証の往復を省いて初バイトが 250 → 183 ms になった
  - 避けること: `runCatching` で固定の失敗を握りつぶすこと
  - 作者の失敗: VPN アプリではホットスポットのクライアントの通信を捕まえられない(:19)。子プロセスは強制終了される(:23)
- 読んだ範囲: 端末の中継・ネットワーク・サービス、CLI、文書、主なテスト。読んでいないのは画面、細かい符号化のクラス、配布関係

### wulliwui/cellular-proxy-bridge
家の Wi-Fi に「LAN 専用の仮の接続」で入り、端末の既定のネットワークをモバイルのまま保つ HTTP プロキシ。**固定とネットワークの変化の扱いは 10 件で一番丁寧。**

- 基本: https://github.com/wulliwui/cellular-proxy-bridge 、`061a01a`(2026-11-24)、v1.1.0、Java 約 2,560 行、MIT、Android 13 以上
- 構成: PC は LAN から HTTP CONNECT(8899)。`WifiNetworkSpecifier` から INTERNET を外して接続する(`LocalWifi.java`:31-44)。普通の Wi-Fi が既定のネットワークになったら仮の接続を放し、待ち受けも閉じる(`NetworkMonitor.java`:173-184, 283)
- モバイル回線への固定(`app/src/main/java/cn/cellularbridge/app/`)
  - 上のまとめのとおり、3 つの条件が揃うまで使わない(`NetworkMonitor.java`:108-133, 271-276)
  - 名前解決もソケットも同じ `Network` から(`ProxyServer.java`:195, 220)。ネットワークが無ければ 503(:148-151)
- ネットワークが変わったとき: 前のネットワークを使うセッションを全部閉じる(`ProxyServer.java`:85-100)。接続ができた直後にもネットワークが変わっていないか確かめ、変わっていれば捨てる(:257-265)
- 中継の構成: スレッドは 16 + 16 で固定。最大 16 接続で、超えたら 503(:35-48, 127-138)。16 KiB のバッファ。UDP なし。宛先は公開アドレスだけ(:242-255)、宛先ポートは既定で 443 だけ(`BridgeConfig.java`:43)
- ハードコードされた値: ハンドシェイク 7 秒、名前解決と接続で合計 12 秒、1 アドレス 4 秒、無通信 120 秒。すべて絶対時刻の期限で管理する。Wi-Fi の再試行は 2 秒後、要求の期限は 60 秒(`NetworkMonitor.java`:22-23)。期限切れの後は自動で戻らない(:232-238)
- テスト・実測: Redmi M2012K10C(Android 13)で、データ OFF にすると新規は 503、既存は切断、戻すと同じアドレスで再開(`README.md`:44-48)。自動テストは無し。画面オフの検証記録も無し。WakeLock を持たない
- 安全性: 認証は必須。初回に乱数でパスワードを作る。比較は定数時間。ログに宛先を書かない
- 自作の参考になる点
  - 参考になる点: `onAvailable` で即使わず、能力とブロック状態が揃うまで待つ。ネットワークが変わったら前のネットワークの接続を閉じる。接続の直後にもう一度確かめる。ネットワークの判定はイベントだけで進む(無通信の確認は 1 秒ごと。`ProxyServer.java`:61)
  - 参考になる点: 「データを切って、Wi-Fi から漏れないことを見る」対照テストを合格の基準にしたこと(方針書 `蜂窝桥 Android 局域网 HTTP 代理实施方案.md`:54-62)
  - 避けること: 16 接続の上限は、複数のページを開く用途には小さい(推測)
- 読んだ範囲: ほぼ全部。読んでいないのは `MainActivity.java` と英語の README

### wadn2008/CellSocks-Gateway
SOCKS5、Shadowsocks、閲覧用のWeb ページを持つ LAN 向けのゲートウェイ。失敗の記録がコメントに多い。一方、復帰の部分に不具合がある。

- 基本: https://github.com/wadn2008/CellSocks-Gateway 、`ad8f76b`(2026-08-08)、v1.4.1、Kotlin、GPL-3.0-or-later(コードの流用には注意)
- 構成: SOCKS5 0.0.0.0:1080、Web ページ 0.0.0.0:8080。sing-box の Shadowsocks エンドポイントも自前の SOCKS5 を通る
- モバイル回線への固定(`app/src/main/java/com/cellsocks/gateway/net/CellularNetworkManager.kt`): `bindSocket` を接続の前に行い、ネットワークが無ければ拒否する(:164-203)。SIM を指定できる(:86-91)。名前解決もモバイルで、60 秒キャッシュし、ネットワークが変わったら捨てる(:102-104, 226-242)。使うのは先頭の 1 アドレスだけ(:240)
- **見つけた不具合(コードの読み)**
  1. **サーキットブレーカーが開いたまま戻らなくなりうる。** 5 回失敗すると 15 秒拒み、その後 3 件だけ試す(`ProxyService.kt`:227、`CircuitBreaker.kt`:47-65)。試した 3 件がどれも「その宛先だけの失敗」だと、成功も失敗も数えない(`Socks5Connection.kt`:132-134, 166-168)。HALF_OPEN には時間による回復手段がないので、他の接続が成功を記録しない限り、以後は全部拒む。作者はこの種の問題に気づき、直したつもりでいる(:160-165)
  2. **ネットワークが戻ってもサーキットブレーカーは戻らない。** ネットワークの復帰で呼ぶはずの `reset()`(`CircuitBreaker.kt`:84-88)は、どこからも呼ばれていない
  3. **瞬断を 3 秒待つ仕組みがほぼ効かない。** 最後に使えた時刻を `onAvailable` でしか更新しない(`CellularNetworkManager.kt`:99, 108-117, 189-190)。3 秒以上つながっていた後の瞬断は、待たずに失敗する。名前での接続はその前の名前解決で即失敗する(:233-234)
  4. 古いネットワークの `onLost` でも状態を「使えない」にする(:116)。通信はできるのに表示だけ不可になりうる
- 中継の構成: 1 接続に 2 スレッド、64 KiB × 2。最大 512 接続(`Socks5Server.kt`:34-38)。UDP あり。書き込みで詰まった接続を 30 秒ごとの監視で切る(`Relay.kt`:73-93)
- ハードコードされた値: ハンドシェイク 15 秒、接続 10 秒、無通信 10 分(`Socks5Connection.kt`:60-73)。10 分の理由は、モバイルの NAT が FIN も RST も出さずに消えるから。sing-box の再起動は 5 → 60 秒で最大 5 回(`ProxyService.kt`:438-459)
- 省電力: WakeLock、WifiLock(上の注意のとおり)、電池の制限なしの案内、`adb shell dumpsys deviceidle whitelist`(`README.md`:130-144)
- テスト: `stress/stress_test.py` が機内モードの入れ切り中に探査し、ON の間に成功したら「Wi-Fi へ漏れたかも」と判定する(:510-515)。結果の数値は無し。実機での DNS 漏れと UDP は未検証と書いてある(`CHANGELOG.md`:36)
- 安全性: SOCKS5 は既定で認証なし(`Settings.kt`:28-30)。Web ページは LAN へ接続元・宛先・ログを見せる。同梱の `libbox-1.13.16-arm64.aar` は、記載の SHA-256 と一致した(どこで作られたかは確かめていない)
- 自作の参考になる点
  - 参考になる点: 宛先ごとの失敗と、ネットワークそのものの失敗を分けて数える考え方(`Socks5Connection.kt`:124-134)
  - 作者の失敗: Kotlin の `Dispatchers.IO` は 64 本が上限で、画像の多いページ 1 枚で全体が固まった(`GatewayDispatchers.kt`:8-35)。コルーチンの cancel ではブロック中の I/O は止まらず、ソケットを閉じる必要がある(`Socks5Server.kt`:47-53)
  - 避けること: サーキットブレーカーのような状態機械を、ネットワークの復帰イベントとつながずに置くこと
- 読んだ範囲: ネットワーク、サーキットブレーカー、中継、サービス、負荷テスト、文書。読んでいないのは画面、Web ページの HTML、統計、単体テスト

### TheKevinWang/LTE_Proxy
同じ Wi-Fi の PC へ SOCKS5 を出し、モバイルへ流すアプリ。固定は拒否する側で正しい。起動と復帰の扱いに弱点がある。

- 基本: https://github.com/TheKevinWang/LTE_Proxy 、`e10cc6f`(2026-03-21)、Kotlin 約 6,000〜7,100 行(数え方による)、MIT、targetSdk 36
- モバイル回線への固定(`app/src/main/java/com/example/lte_proxy/network/cellular/CellularNetworkManager.kt`): `requestNetwork`(:164-215)、名前解決(:79-82)、`socketFactory`(:84-95)。ネットワークが無ければ例外にして拒否する(:219-221)
- ネットワークが変わったとき(`service/ProxyForegroundService.kt`:328-366)
  - 失うと新規を拒み、**中継中を全部閉じる**。戻ると自動で再開する。イベントで動く
  - `onLost` は、現在のネットワークと違う `Network` の喪失でも状態を LOST にする(`CellularNetworkManager.kt`:185-198)。新しいネットワークが先に来て古いネットワークが後で消える順番だと、全部閉じて止まったままになりうる(推測。この順番が実際に起きるかは未確認)
- 起動: Wi-Fi の IP が無いとエラーで終わる(`ProxyForegroundService.kt`:180-192)。モバイルを 15 秒待ち、だめなら諦める(`CellularNetworkManager.kt`:55-76)。このとき開始のフラグを下ろすので、後からネットワークが来ても**自動では始まらない**(`ProxyForegroundService.kt`:200-211, 329)
- 中継の構成: SOCKS5 の CONNECT だけ。1 接続に 2 本、32 KiB(`TrafficRelay.kt`:26)
  - 片側の終了で両方を閉じる(:107-109, 85-92)。half-close を使う相手では、応答の末尾が切れうる(推測)
  - 無通信の確認のため、全接続が 1 秒ごとに読み取り期限で起きる(:40-41, 116-120)
  - 受信のたびに接続の一覧を再作成し、それが通知の更新にもつながる(`ProxySessionManager.kt`:239-255、`ProxyForegroundService.kt`:123-128)
- ハードコードされた値(`SettingsModels.kt`:28-44): 最大 10 接続、接続 10 秒、無通信 300 秒。設定で変えられる。ハンドシェイク 10 秒(`Socks5Server.kt`:99)。Wi-Fi の IP は 5 秒ごとのポーリング(`ProxyForegroundService.kt`:144-151)
- テスト・実測: 実機の e2e が、認証なしで失敗、誤ったパスワードで失敗、正しいパスワードで成功、**直接の IP とプロキシの IP が違うこと**を確かめる(`scripts/run-live-auth-e2e.ps1`:154-193)。結果の数値は無し
- 安全性: 0.0.0.0 で待ち受け、既定は認証なし。接続元は私設アドレスとループバックだけ(`Socks5AuthValidator.kt`:11-23)。起動時に icanhazip.com へ出る。`autoStartOnBoot` の設定はあるが、Manifest に起動時の受信部が無い
- 自作の参考になる点
  - 参考になる点: ネットワークの喪失で新規を止めて既存を閉じ、復帰で再開する流れ。e2e の「2 つの IP が違う」判定
  - 避けること: 起動時の待機が切れた後、ネットワークの到着イベントを捨てること。dataSync での常駐
- 読んだ範囲: ネットワーク、サーバー、中継、サービス、e2e、設定、README。読んでいないのは画面、統計と診断の保存、`Socks5Handshake.kt`、単体テスト

### hect0x7/android-proxy-server
Netty を使った HTTP / SOCKS5 プロキシ。**モバイル回線への固定は無い。** 端末の既定の経路から出るのが仕様。

- 基本: https://github.com/hect0x7/android-proxy-server 、`a785282`(2026-09-15)、Kotlin 中心で約 3,960 行、Apache-2.0
- 構成: 0.0.0.0 の 8080(HTTP)と 1080(SOCKS5)。PC は LAN から接続する。他の VPN アプリと共存するため、既定の経路に従う(`README.md`:23, 52)。Kotlin のコードに `ConnectivityManager` も `bindSocket` も無い(検索で確認)。Wi-Fi がオンなら自宅回線から出る
- 中継の構成(`proxycore/src/main/java/com/hect0x7/proxy/core/internal/`)
  - 10 件で唯一のイベントループ型。受け付け 1 本と、Netty の既定の数のワーカースレッド(`ProxyRuntime.kt`:30-31)
  - 相手が詰まると読み取りを止める(`RelayHandler.kt`:31-34)。ただし CONNECT でない HTTP の下りでは、クライアント側に `RelayHandler` が無く、読み取りが止まらない(`http/HttpProxyHandler.kt`:120-124)。大きな平文 HTTP と遅いクライアントの組み合わせでメモリが増えうる(コードの読み)
  - 接続数の上限、ハンドシェイクの期限、無通信の期限はどれも無い。あるのは接続の 10 秒だけ(`socks/Socks5ProxyHandler.kt`:175)
  - 名前解決の方法を指定していない(:88-104)。Netty の既定は OS の解決をイベントループの上で待つので、遅い DNS が他の接続も止めうる(Netty の一般知識による推測)
- 省電力: WakeLock、specialUse、電池の最適化の除外。START_NOT_STICKY なので、強制終了されたら自動では戻らない(`app/src/main/java/com/hect0x7/proxy/ProxyService.kt`:101)
- 安全性: 認証なし(固定)。外部への送信は無いと書いてある(`README.md`:44)。`ProxyService` と `proxycore` の読んだ範囲でも見当たらない
- 自作の参考になる点
  - 参考になる点: 起動後に自分の待ち受けへ 1 回つなぎ、届いてから「起動した」と報告する(`ProxyRuntime.kt`:97-126)
  - 避けること: 無限ループを防ぐため、ループバックからの接続を全部拒む(`SelfConnectionGuard.kt`:6-13、`ProxyRuntime.kt`:78-82)。**adb forward と両立しない**
- 読んだ範囲: `proxycore` の中継・起動部分、サービス、英語の README と導入文書、AGENTS.md(データとして読んだだけ)。読んでいないのは画面、統計、`HttpTarget.kt`、テスト、SECURITY / PRIVACY

### MariusTu/MobileProxy
Wi-Fi から入りモバイルへ出す SOCKS5。外部ライブラリなしの Kotlin 6 ファイル。**小さくて、漏らさない設計が一番見通しやすい。** コードは AI が書いた、と作者が明記している(`README.md`:6)。

- 基本: https://github.com/MariusTu/MobileProxy 、`a5b1529`(2026-12-16)、Kotlin 約 1,400 行(全体で約 1,800〜2,300 行)、MIT、Android 8 以上、targetSdk 36
- モバイル回線への固定(`app/src/main/kotlin/lt/mobileproxy/`): `requestNetwork`(`ProxyService.kt`:99-136)、名前解決(`Socks5Server.kt`:209)、`bindSocket`(:229)。Wi-Fi へはフォールバックしない。IPv6 の宛先は拒否する。外から見える IP を必ずモバイルの IPv4 にするため(:204-206)
- ネットワークが変わったとき
  - ネットワークと LAN のイベントをすべて 1 本のスレッドへ集め、`reconcile()` が「あるべき状態」を計算する(`ProxyService.kt`:39, 176-251)。ネットワークか待ち受けアドレスが変われば、サーバーごと再作成する(:193-196)
  - 再作成するときは全ソケットを閉じる(`Socks5Server.kt`:91-98)。モバイルが無い間は待ち受けも閉じるので、PC からは接続拒否がすぐ返る(推測)
  - 待ち時間の定数も、ポーリングも無い
  - 弱点: 待ち受けの開始に失敗したとき、次のネットワークのイベントまで再試行しない(`ProxyService.kt`:247-250)。accept が例外で終わると、アドレスが変わるまで待ち受けが戻らない(`Socks5Server.kt`:104-110 と `ProxyService.kt`:194。コードの読み)
- 中継の構成: 1 接続に 2 スレッド、64 KiB ずつ。half-close に対応(:296-324)。最大 256 接続(:348)。UDP なし。**無通信の期限なし**(:248-251)。keepAlive は OS の既定のまま
- ハードコードされた値(:347-352): ハンドシェイク 15 秒、接続 15 秒、認証失敗の待ち 1 秒
- Wi-Fi と同時に使うとき: Wi-Fi は固定 IP・ゲートウェイなしで使う前提。Wi-Fi 側にインターネットがあれば「他のアプリが漏れる」と警告する(`ProxyService.kt`:259-284)
- テスト: 無し
- 安全性: 認証は既定で必須。初回に 24 文字の乱数を作る(`ProxySettings.kt`:10-15, 57)。認証を切るには接続元の一覧が必要(`ProxyService.kt`:211-215)。待ち受けは LAN の IP だけ。認証失敗は全体で 1 秒に 1 回まで(`Socks5Server.kt`:177-178)。端末自身、私設ネットワーク、Wi-Fi のサブネットは宛先にできない(:286-294)。パスワードは平文で保存し、バックアップは切ってある
- 自作の参考になる点
  - 参考になる点: イベント → 1 本のスレッド → `reconcile()` という形。順番の競合が起きにくく、状態の食い違いも減る
  - 参考になる点: 宛先の制限。PC 側のクライアントが端末や自宅 LAN へ入るのを防ぐ
  - 変える必要がある点: 待ち受けが LAN の IP だけなので、USB で使うならループバックの待ち受けが必要
- 読んだ範囲: `ProxyStatus.kt` を除く Kotlin 全部、Manifest、README、RELEASING

### proxidize/proxidize-android
外部の frp サーバーへ逆向きにつなぎ、端末を HTTP プロキシにする旧製品。作者自身が保存用と書いている(`README.md`:5, 205)。参考にするより、**避ける例**として読む。

- 基本: https://github.com/proxidize/proxidize-android 、`54c6e0a`(2026-06-08)、Kotlin / Java は薄く、中身は frp を固めた `app/libs/connlib.aar`(30 MB)。ライセンスは**非商用限定・再配布不可**
- 構成: 端末の frpc → 外部の frps → 利用者。PC と直接はつながない。既定では作者が用意した共用のサーバーを使い、その認証情報の管理に問題がある(悪用を避けるため、場所と詳細は省いた)
- IP の変更方法: README は自動・手動・URL での変更を書く(:136-180)が、**このコードには無い**。SOCKS も無い。作るのは frp の `http_proxy` だけ(`LoginActivity.kt`:296-301)
- モバイル回線への固定: 無し。`ConnectivityManager` を使うコードが無く、Manifest にネットワークの権限も無い
- 復帰: 自前の処理は無い。接続の成否は**3 秒の固定時間の待機後**にログを読み、「port already used」が無ければ成功とみなす(:99, 109-145)。つながっていなくても、ログに 1 行あれば成功と出る。初回の接続に失敗したら終わる設定(`login_fail_exit = true`、:294)
- 安全性
  - frpc の管理画面を **0.0.0.0:7400、admin / admin** で開く(:285-288)。同じネットワークの誰でも設定を見たり変えたりできるおそれがある
  - プロキシの利用者名とパスワードは各 4 文字(`Utils.kt`:8)。暗号用ではない乱数で作り、通知にも表示する(:190-191)
  - `connlib.aar` と `server/server` はビルド済みで、元のソースと作り方が無い。`server/server` は git の一覧にはあるが、手元の作業フォルダには無かった(理由は未確認)
- 自作の参考になる点: なし。避けること: 固定時間の待機とログの文字列による成否判定、固定の管理パスワード、共用の中継サーバー
- 読んだ範囲: Kotlin / Java 全部、Manifest、設定、README。ビルド済みの部分は中のファイル名だけ見た

### saugatsigdelyt-sys/mobileproxy
**proxidize-android の複製で間違いない。** `e17e464`(2026-08-25)。git の中身のハッシュを全ファイルで比較した。コード、`connlib.aar`、`server/server`、ライセンスは完全に同じ。

- 違いは README(proxidize の古いバージョンと見られる)、ロシア語の README の追加、`.gitignore`、画像などの削除、`assets/connection.log` の欠落だけ。元のライセンスは再配布を認めていない
- `.gitignore` の `*.log` で空の `connection.log` が落ちたと見られる。`LoginActivity.kt`:114 がこのファイルを開くので、ここで例外になり、接続情報も出ず常駐サービスも始まらないはず(コードの読み)
- README は Play プロテクトを切るよう勧め、検知を避けるためバイナリのハッシュを変えたと書く(:373-379)。**導入しないこと**

---

## 全体のまとめ: 自作の参考になる点

事実の整理であり、設計の決定ではない。

1. **漏れは「例外の扱い」で起きる。** 漏れる 2 件も `bindSocket` は呼んでいる。失敗を握りつぶすか、フォールバックしていた(tetherless `CellularNetwork.kt`:50-58、stepanic `HttpProxyHandler.kt`:85-103)。
2. **イベントだけで組めている例がある。** MobileProxy の `reconcile()` と、cellular-proxy-bridge の条件が揃うまで待つ形には、ネットワークの状態を監視するポーリングが無い。
3. **「現在のネットワーク」の喪失かどうかを必ず確かめる。** 確かめずに状態を変えているのが CellSocks(:116)と LTE_Proxy(:185-198)。
4. **無通信の期限は各作者でばらばら。** 無期限(SocksBypass、stepanic、MobileProxy、hect0x7)、120 秒(cellular-proxy-bridge)、5 分(tetherless、LTE_Proxy)、10 分(CellSocks)。理由を書いているのは CellSocks だけ。
5. **USB を主にした実装は無かった。** ループバックで待つ形と、その接続元をどう認めるかは、参考にできる例がこの 10 件には無い。
6. **複数台を扱うものも無い。** stepanic に計画があるだけ(`docs/2026-10-01-relay-fleet-design.md`:3)。
