# B. 端末側の中継エンジン

調査日: 2026-12-20。対象は 4 件。ソースを読んだだけで、ビルドも実行もしていない。
「コード読み」と書いた不具合は、動かして確かめたものではない。「推測」は推測。
実測値はすべて作者のもので、Pixel 8 や povo で計測した値は無い。

## 4 件の比較

| | 5G-Proxy-Pro | proxcell | heiher/socks5 | socks-tether |
|---|---|---|---|---|
| エンジン | C + epoll | Kotlin + Selector | C(手元に無い) | Kotlin + ブロッキング |
| モバイル回線への固定 | requestNetwork を保持 + bindSocket | 同左 | インターフェイス名の設定だけ | 無し |
| Wi-Fi がオンのとき | 漏れない | 漏れない | 初期設定では既定の回線に従う | 既定の回線に従う |
| ネットワークを失ったとき | 接続を残し、新しいネットワークが来たら切る | その場で全部切る | アプリ側に処理なし | 処理なし |
| 同じ Network のまま IP が変わったとき | 検出して切る | 検出しない | 処理なし | 処理なし |
| スレッド | 常駐約 205 + Java 側 | 1 + DNS 最大 4 | 設定(既定 workers 4) | TCP 1 本に 2、UDP は 3 |
| 1 接続のバッファ | 64KB×2 | 16KB×2 | 不明 | 32KB×2 |
| 上限 | 1000 | 128 | 不明 | 無し |
| UDP | あり | 無し | あり(README) | あり |
| 認証の既定 | 無し | 無し(機能も無い) | 無し | 無し(機能も無い) |

---

### tokyoxpa3/5G-Proxy-Pro

Android 端末を SOCKS5 サーバーにして、出口をモバイル回線に固定するアプリ。実機での失敗と修正が、コメントと変更履歴に大量に残っている。4 件の中で情報量が最も多い。

パスの略記: `C/` = `app/src/main/cpp/`、`K/` = `app/src/main/java/com/tokyoxpa3/androidproxy/`、`SVC` = `K/Socks5ProxyService.kt`、`CL/` = `fastlane/metadata/android/en-US/changelogs/`

**基本**
- https://github.com/tokyoxpa3/5G-Proxy-Pro 、コミット `5861b242cede862d6cd57ff0ab7573e842e6839d`(2026-12-13)。手元の履歴は 1 件だけ。
- 約 19,400 行(画像を除く)。中心は `C/simple-socks5.c` 3390 行と `SVC` 1747 行。バージョンは 1.9.2。MIT。

**構成**
- 端末アプリだけ。PC 側と中継サーバーは同じ作者の別製品で、このリポジトリには無い。
- 流れ: LAN のクライアント → C の SOCKS5 → JNI → Kotlin で bindSocket と connect → `ParcelFileDescriptor.fromSocket().detachFd()` で fd を C に渡す(`SVC:1642-1694`)。

**IP の変更方法**
- 自分では変えない。別アプリ(Tailnet Relay)が IP を変えたあと、ContentProvider の `ip_rotation_completed` を呼ぶ。受けた側は古い接続を切る(`K/RotationBridgeProvider.kt:33-42`)。
- 呼び出し元は UID からパッケージ名を調べて確認する(同 :45-53)。
- この通知が必要な理由: 短い機内モードのあと、同じ Network のまま IP だけ変わる ROM がある。その場合 onAvailable は来ない(同 :16-19)。

**モバイル回線への固定**
- requestNetwork(CELLULAR + INTERNET)を、サービスが動く間ずっと保持する(`K/network/CellularNetworkManager.kt:134-216`)。
- 以前は「一度だけ要求してすぐ放し、あとは眺める」だった。Wi-Fi が既定の端末で回線が回収され、5 分で 16 回再作成し、163 本が切れた(同 :200-205、`CL/20.txt`)。
- 起動時はネットワークを最大 15 秒待つ。次に実際に bindSocket を試し、失敗したら起動を拒否する(`SVC:639-660`、`:1359-1370`)。VPN の有無は、拒否する理由の文言にだけ使う。以前は VPN があるだけで起動を拒んでいた(`CL/21.txt`)。
- 失効した Network への bind は EPERM になる。そこで、先に INTERNET 能力を確認する(`SVC:1572-1581`)。
- モバイル回線が無ければ -1 を返して接続失敗にする(`SVC:1573`)。既定の回線へフォールバックする経路は無い。UDP も同じ関数を通る。
- 名前解決は DnsResolver に Network を渡す。待機時間は最大 2 秒で、過ぎたら取り消す(`SVC:250-290`)。同時 16 件まで(`SVC:156`)。
- 以前の `Network.getAllByName` は途中で止められない。ネットワークが悪くなると 4 本のスレッドが全部固まり、新しい接続が通らなくなった(`SVC:212-216`)。
- DNS の保存は成功 5 分、失敗 3 秒、256 件(`K/DnsCache.kt:15-18`)。実際の TTL は見ない。ネットワークが変わったときも消さない。消すのは再構築と停止のときだけ(`SVC:1324`)。

**健康状態の分け方**
- OK / BLOCKED_BY_VPN / CELLULAR_STALLED / NETWORK_DEAD の 4 つ(`K/network/NetworkHealthClassifier.kt:21, 53-71`)。
- VPN のせいと判定するのは「bind 失敗、VPN あり、モバイル回線は VALIDATED」がそろったときだけ。このときは再作成しない。再作成しても直らず、接続が切れるだけだから。
- CELLULAR_STALLED は「bind はできるが、データが返らない」状態。

**ネットワークが変わったときの古いソケット**

| 起きたこと | 見つけ方 | 動き |
|---|---|---|
| ネットワークを失った | onLost | 接続は**わざと切らない**。切るとクライアントがすぐ再接続し、全部失敗するため(`SVC:1084-1097`) |
| 別の Network が来た | onAvailable | 古い接続を切る(`SVC:1063-1076`) |
| 同じ Network で IP だけ変わった | onLinkPropertiesChanged で IP アドレスを比較する(`CellularNetworkManager.kt:166-183`)。IPv6 の一時アドレスは除く(同 :290-301) | 同じく切る(`SVC:1109-1117`) |
| 携帯会社側の出口だけ変わった | STUN を 15 秒ごと、接続が無ければ 30 秒ごと。5 分ごとに HTTPS でも確認(`SVC:336-364, 931-956, 1162-1239`) | 同じく切る |

- STUN(UDP)と HTTPS(TCP)は、NAT が別のことがある。そのため別々に前回と比較する(`SVC:1199-1208`)。
- 切断方法: close ではなく、SO_LINGER(0) を付けて shutdown する(`SVC:1281-1303`)。C 側が EOF を見て、いつもの手順で閉じる。
- shutdown だけでは足りなかった。送り残しがカーネルに残り、最大 120 秒の間隔で再送を続けた。IP を 3〜4 回変えると、残った接続 62 本、未送信 69.3MB。新しい接続は 1 本約 290KB/s に落ちた(`SVC:1257-1272`)。別の記録では TCP のメモリが 201,903 ページまで増えた(`C/simple-socks5.c:219-222`)。
- UDP は sendto が ENETUNREACH などを返したらフラグを立て、5 秒ごとのクリーンアップで回収する(`C/simple-socks5.c:1758-1763, 2381-2393`)。以前は DNS の失敗率が 88% になった(同 :1543-1547)。
- コード読み: 5 秒以内の 2 回目の切断は、後回しではなく省かれる(`SVC:1072-1076, 1115`)。続けて 2 回変わると、2 回目の古い接続が残りうる。出口の確認は抑制を通らないので、IP が違えば後から検出できる(`SVC:1236`)。

**中継の構成**
- スレッド: TCP の epoll 4(`C/simple-socks5.c:63`)、UDP の epoll 4(:1489)、ハンドシェイク用 192(:2709、スタック 128KB)、UDP の DNS 4(:1624)、待ち受け 1。合計で約 205 本が常駐する。ほかに Java 側の connect 用が 8〜16 本(`SVC:161-167`)。
- ハンドシェイク用が多い理由は、DNS と connect で止まる作りだから。
- 上限 1000 接続(:64)。バッファは 64KB×2(:61, 1242-1243)。1000 本なら約 128MB になる(計算値)。作者のメモリ実測は見つからなかった。
- ソケットのバッファは TCP 3MB(:331-337)、UDP 2MB(:353)。Android の UDP の既定は 229KB で、QUIC の短い集中で落ちた(:339-351)。
- 固定のスロット表と世代番号を使う。epoll に渡すのは「世代と番号」で、メモリは解放しない。遅れて届いた古いイベントは世代が違うので捨てる(:86-90, 186-199)。以前は解放を 16 回分遅らせる方式で、クラッシュが続いた。
- 根本の原因は fd の二重持ち。`fromSocket()` は dup なので、Java と C の両方が閉じないと幽霊が残る(:48-51, 581-587)。順番も決まっている。Java を先に、C を後に閉じる。逆だと、再利用された fd 番号の別の接続を閉じてしまう(:589-594)。
- バックプレッシャー: 送り残しがある向きは、読み取りの通知を外す(`C/conn_forward.c:3-35`)。
- クローズ処理: 正常に終わったら FIN、異常のときだけ RST(`C/simple-socks5.c:226-251`)。未送信量を返す TIOCOUTQ は、実は「ACK がまだの量」。モバイル回線ではほぼ常に 0 より大きく、正常な接続まで RST にして末尾が欠けた(`C/conn_forward.h:372-394`)。
- 半閉じ: 相手が閉じたあと 2 秒待つ。データが進んでいる間は待機時間を延ばす(`C/conn_forward.c:42-51`)。
- 待ち受けは LAN の個別アドレスと loopback だけ。携帯側には出さない。Wi-Fi を切るとカーネルが待ち受けを閉じ、戻しても復活しないため、1 秒ごとに突き合わせる(`C/simple-socks5.c:2926-2938, 3156-3172`)。
- UDP: 標準の 0x03 と、TCP に載せる独自の 0x04。0x03 は送信元を制御接続の相手と照合する(:2106)。
- IPv6: あり。IPv6 を先に試し、250ms 後に IPv4 も始める(`K/HappyEyeballs.kt:20`)。
- 認証: 既定は無し。ユーザー名とパスワードの両方を入れたときだけ有効(:2656-2673)。

**「止まった接続」の判定がたどった道**

この判定は、1.9.2 までに何度も直されている。

1. 1MB/5 秒のあと 30 秒無音なら切る。動画(約 60KB/s)が対象にならず、300 秒待たされた(`CL/35.txt`)。
2. 32KB/2 秒のあと 4 秒無音なら切る、を追加。低速の音声が対象にならなかった(`CL/36.txt`)。
3. 直近の平均と比較し、20 秒無音なら切る、を追加。上りの小さな通信が判定を狂わせたので、下りだけを見るようにした(`C/conn_forward.h:199-220`)。
4. 2 時間で 105 本を自分で切っていたと判明。多くは「相手が送っていないだけ」だった。再接続は 0.5 秒以上かかり、切らないほうが速い(`docs/stall-research-2026-12-10.md:42-60`)。
5. TCP_INFO を導入。「送ったのに 3 秒 ACK が無い」ときだけ早く切る(`C/conn_forward.h:321`、`CL/37.txt`)。
6. それでも誤判定が出た。「直前 6 秒以内に速かった」を条件に追加した(`C/conn_forward.h:132-150`、`CL/42.txt`)。

**復帰**
- 健康確認は 15 秒ごと。受信が増えていれば探らない。満載のとき、確認のほうが時間切れになって切ってしまったため(`SVC:760-774`)。3 回続けて失敗で再作成する。
- ネットワークを失って 60 秒たったら requestNetwork を再度呼び出す(`SVC:435-451`)。要求が、通知なしで無効になることがあるため。「アプリを開くと直る」症状の正体だった(`CL/39.txt`)。
- 凍結の検出: 15 秒の待機が 35 秒以上かかったら、OS に止められていたと記録する(`SVC:720-738`)。
- START_NOT_STICKY(`SVC:551-557`)。端末起動時の自動開始は既定でオフ。理由は、認証なしのプロキシが勝手に開くのを避けるため(`CL/24.txt`)。
- ネットワークが変わるたびに全体を再作成する旧設計はやめた。ハンドシェイク用 192 本の終了待ちと全切断を繰り返したため(`SVC:1052-1060`)。

**省電力**(実機は Xiaomi、HyperOS 2、Android 15)
- PARTIAL_WAKE_LOCK を期限なしで持つ(`SVC:527-528`)。前景サービスは connectedDevice。
- 「モバイルデータを常に有効」が重要。0 にすると、Wi-Fi が既定のときにモバイル回線が本当に解放された。1 に戻すと復活した(`docs/env-check-universal.md:223-226`)。requestNetwork を保持しているのに解放された条件は、文書からは分からない。
- 5G の省電力機能は、4G と 5G の行き来で IP の変化を招く(同 :28, 40)。

**ハードコードされた値**(特記以外は設定で変えられない)

| 値 | 場所 | 根拠 |
|---|---|---|
| ネットワークの初回待ち 15 秒 | `SVC:639` | 記載なし |
| DNS 2 秒 | `SVC:276-278` | ハンドシェイクが許せる遅れ |
| connect 2 秒 + 全体で 0.5 秒 | `SVC:1638-1639` | 5 秒、3 秒と短くしてきた |
| IPv4 を遅らせる 250ms | `K/HappyEyeballs.kt:20` | RFC 8305 |
| 失敗後の sleep 50ms | `SVC:1677` | 遅れて成功した接続の回収 |
| 切断の抑制 5 秒 | `SVC:334` | 続けて切らないため |
| 健康確認 15 秒、3 回 | `SVC:377, 848, 884` | 記載なし |
| ネットワークの再要求 60 秒 | `SVC:451` | 空回りと気づくまでの時間の折り合い |
| 出口の確認 15 / 30 秒、5 分 | `SVC:344-364` | 通信量と電池 |
| idle TCP 300 秒、UDP 360 秒 | `C/simple-socks5.c:67, 74` | UDP は相手側の 330 秒より長くした |
| keepalive 30/10/3(約 60 秒) | `C/simple-socks5.c:395-404` | 以前の約 11 秒は健康な接続を切った |
| 半閉じの猶予 2 秒 | `C/conn_forward.h:29` | fd の枯渇を防ぐ |
| ハンドシェイクの送受信 各 3 秒 | `C/simple-socks5.c:2822-2826` | 遅いクライアントへの備え |

**テスト・実測**
- 判定を純粋関数に切り出し、PC 上でテストする。JNI を差し替え、本物のソケットで epoll 全体を動かすテストもある(`app/src/test/cpp/epoll_integration_test.c`)。
- 実測: Cloudflare の 50MB を 29 本、27MB/s、1 秒以上の空白 0、再送 0(`docs/stall-research-2026-12-10.md:25`)。
- toybox の `ss` には rtt や unacked が出ない。`/proc/net/snmp` と `/proc/net/netstat` を使った(同 :16-17)。

**コード読みで見つけた不具合**(実行では確かめていない)
1. 上りの末尾が欠けうる。クライアントが FIN を送ると client_eof が立ち(`C/simple-socks5.c:806-811`)、以後は読まない(同 :750、`C/conn_forward.c:12-15`)。受信バッファに残った分が捨てられる。下り側の同じ不具合は修正してある(`C/conn_forward.c:21-27`)。
2. クライアントの FIN をサーバーへ伝えない。クライアントが半閉じし、応答まで 2 秒以上進展が無いと切る(`C/simple-socks5.c:816-829, 893-903`)。
3. 「再作成は 2 回まで」の上限が効かない。回数はループの中の変数(`SVC:710`)で、再作成するとループごと新しくなり 0 に戻る(`SVC:850-857`)。変更履歴は上限 2 と書いている(`CL/27.txt`)。
4. UDP の DNS 保存は、ホスト名だけで引き、ポート込みの宛先を返す(`C/simple-socks5.c:1426-1442, 1863-1864`)。同じホストの別のポート宛が、60 秒間、最初のポートへ送られうる。

**README とコードの差**
- 「20 秒の heartbeat」(`README.md:41`)に当たる処理は見つからなかった。
- 「自分からは外へ出ない。IP の確認はボタンを押したときだけ」(`README.md:275-281`)。実際は 15〜30 秒ごとに STUN、5 分ごとに HTTPS で外へ出る(`SVC:931-956`)。
- 外部への健康確認は「10 秒ごと」(`README.md:279`)。実際は 15 秒で、通信があれば省く。
- README に出る関数 `handle_udp_tcp_session()`(:253)は、現在の C に無い。

**安全性**
- 通信先: stun.l.google.com、stun.cloudflare.com、api.ipify.org、ipv4.icanhazip.com(`K/network/PublicIPChecker.kt:290-298`)、gstatic / apple / miui の確認用 URL(`SVC:1344-1348`)。
- root は不要。既定で認証が無いので、同じ LAN の誰でも使える。

**自作の参考になる点**
- 参考になる点
  - ネットワークの変化を 4 通りに分け、それぞれ別の方法で見つける。特に onLinkPropertiesChanged と、IP を変えた側からの明示の通知。
  - ネットワークを失った時点では切らず、新しいネットワークが来てから切る考え方。proxcell は逆なので、比較して決める材料になる。
  - 異常のときだけ RST。正常終了は FIN。
  - 「bind できるか」を実際に試す。失敗の理由を VPN、停滞、ネットワークの消失に分ける。
  - スロットと世代番号。fd の持ち主を 1 つにする。
- 避けること
  - Java と C で fd を二重に持つ設計。クラッシュと漏れの元になった。
  - 止まる処理のために 192 本のスレッドを置くこと。
  - 無音の秒数だけで「切れた」と判断すること。作者は何度も修正することになった。
  - 60 秒や 15 秒の定期確認に頼る復帰。ただし、通知が来ない ROM があるという事実は残る。

**読んだ範囲**
- 通読: `simple-socks5.c`、`conn_forward.c/.h`、`jni_bridge.c`、`Socks5ProxyService.kt`、`CellularNetworkManager.kt`、`NetworkHealthClassifier.kt`、`PublicIPChecker.kt`、`HappyEyeballs.kt`、`DnsCache.kt`、`RotationBridgeProvider.kt`、`NativeEngine.kt`、`BootReceiver.kt`、`AndroidManifest.xml`、README(英語)、docs 2 件、英語の変更履歴すべて。
- 一部だけ: `ghost_purge.c`(112 行まで)、統合テスト(冒頭 120 行)、`tools/` の多く(冒頭だけ)。
- 読んでいない: `EnvCheck.kt`、`SettingsDeepLink.kt`、`DebugActivity.kt`、`HotspotManager.kt`、`SelfTest.kt`、`HealthProbe.kt`、`StunMessage.kt`、`AppLog.kt`、`LogExporter.kt`、`conn_state.h`、`socks5_protocol.c`、`udp_conn.c`、`udp_dns.c`、単体テストの大半、中国語と韓国語の README。

---

### nibbl4/proxcell

Wi-Fi Direct で PC をつなぎ、端末上の SOCKS5 / HTTP プロキシからモバイル回線へ出すアプリ。IP を変える機能は無い。設計の理由と実測が文書に残っていて、Kotlin で作るときの参考になる。

パスの略記: `P/` = `android/app/src/main/kotlin/com/nibbl4/proxcell/`

**基本**
- https://github.com/nibbl4/proxcell 、コミット `7cb0d6e6aa9ba6b0d63caa2411e48f6bd6ef0b5c`(2026-12-15)。
- 約 19,700 行(フォントなどを含む)。エンジンは Kotlin、画面は Flutter。Android 13 以上。MIT。

**構成**
- 端末アプリだけ。SOCKS5 は 1080、HTTP は 8080。8080 は PAC と設定ページも配る。
- エンジンを Kotlin だけにした理由はメモリ。画面なしの Flutter は 30〜50MB 増える。Kotlin だけなら約 10〜15MB(`docs/ARCHITECTURE.md:125-136`)。測定条件は書かれていない。

**モバイル回線への固定**
- requestNetwork を保持する(`P/net/CellularBinder.kt:95-163`)。タイムアウト付きの API は使わない。時間切れのあと要求が消えるため(:147-148)。
- 条件に VALIDATED を入れない。APN によっては検証が終わらず、onAvailable が来ない(:79-82)。clearCapabilities も呼ばない。他アプリの VPN が条件に合ってしまう(:102-103)。
- SocketChannel も `bindSocket(channel.socket())` で固定できる。作者が実測で確かめた(:211-221)。順番は bind、connect。
- 名前解決は `Network.getAllByName` を 4 スレッドで行う(:194-199、`P/net/NioProxyServer.kt:232-246`)。5G-Proxy-Pro が「4 本とも固まった」と書いてやめた形と同じ。こちらは待機時間を 10 秒で打ち切るが、スレッドは解放されない(推測)。
- 新しい回線は、最初の 1〜3 秒 DNS が使えない(`P/net/NioProxyServer.kt:695-704`)。
- ネットワークが無ければ SOCKS の失敗を返す。既定の回線へフォールバックしない。
- EPERM や VPN を見分ける処理は、読んだ範囲に無い。

**ネットワークが変わったときの古いソケット**
- onLost で、外向きの接続があるクライアントを全部閉じる(`P/net/NioProxyServer.kt:330-337`)。理由は、壊れた Network のソケットには RST が来ず固まるから。作者の測定では 3ms で閉じた(:318-329)。
- コード読み: 閉じるのはネットワークを失ったときだけ(`P/engine/ProxcellEngine.kt:748`)。onLost なしで別の Network に変わったときや、同じ Network で IP だけ変わったとき(`P/net/CellularBinder.kt:124-126`)は、値を更新するだけ。古い接続は残る。

**中継の構成**
- Selector 1 スレッド。外からの仕事(DNS の結果、ネットワークの喪失、停止)はキューに入れて起こす。ほかのスレッドは channel に触らない(`P/net/NioProxyServer.kt:223-230, 353-356`)。
- バッファは 16KB×2(`P/net/ConnectionRelay.kt:120-124, 293`)。
- バックプレッシャーは 1 つの規則だけ。「空きがあれば読む、データがあれば書く」(同 :186-197)。
- 半閉じは、送り切ってから相手へ伝える(同 :267-279)。5G-Proxy-Pro に無い処理。
- 上限 128。2 倍を超えたら即切断。それまでは理由を返して拒否する(`P/net/NioProxyServer.kt:515-527, 1093`)。
- 例外が出たら、その接続だけ閉じる(同 :572-585)。以前、16 バイトの制御バッファがあふれ、アプリごと落ちた(同 :130-137)。
- 宛先アドレスは 1 つずつ試す。接続の時間切れでは次を試さず拒否する(同 :739-770, 944-948)。IPv6 のパケットが破棄されるネットワークでは IPv4 に進まない(コード読み)。
- UDP と認証は無い。守りは Wi-Fi のパスワードと送信元の確認。

**待ち受け**
- 全アドレスで待ち受け、受けた時点で送信元を /24 で選ぶ。個別アドレスで待つと、Wi-Fi Direct 側で accept が来なかった。アプリの UID で個別アドレスに bind すると、応答が既定のネットワークから出るため(`docs/DESIGN-DECISIONS.md:60-76`)。
- 5G-Proxy-Pro は個別アドレスで待っている。どちらが動くかは、経路や端末で変わる可能性がある(推測)。
- USB(adb forward)経由の接続は loopback に見える。debug ビルドだけで許す(`P/engine/ProxcellEngine.kt:121-122`)。

**復帰と省電力**
- 1 分ごとに自分を点検する。待ち受けが停止していたら再作成する。ネットワークの要求を出せていなければ出し直す(`P/engine/ProxcellEngine.kt:540-567`)。
- 前景サービスは connectedDevice。サービス化の前は、背景で凍結した。ping は通り、待ち受けも開いて見えるのに、accept が止まった(`P/service/ProxyForegroundService.kt:17-21`)。
- wakelock は取らない。取ると CPU がスリープできないため(`docs/ARCHITECTURE.md:361-362`)。5G-Proxy-Pro と逆の判断。
- START_NOT_STICKY(`P/service/ProxyForegroundService.kt:145-149`)。
- 異常終了の検出: 開始時に「動作中」のフラグを書き、正常終了で消す(`P/engine/RunLedger.kt:17-20, 93-102`)。フラグが残っていれば、強制終了されたと分かる。気づくのは、アプリを開いたとき、充電を始めたとき、端末を再起動したときだけ(`P/service/DeathWatch.kt:23-34`)。
- 15 分通信が無いと自動で止まる。接続数ではなくバイト数で見る(`P/power/IdleShutdownWatcher.kt:12-16`)。

**ハードコードされた値**

| 値 | 場所 | 根拠 |
|---|---|---|
| 上限 128 | `P/net/NioProxyServer.kt:1093` | 実測の最大 51 の 2 倍を丸めた |
| idle 300 秒 | 同 :1110 | 60 秒後も 20 本残る一方、SSH を切らないため |
| ハンドシェイク、接続、DNS 各 10 秒 | 同 :1113-1119 | 記載なし |
| 拒否するとき 2 秒、書き出し 2 秒 | 同 :1122-1125 | 通常の 5 分の 1 |
| クリーンアップ 5 秒 | 同 :1140 | 記載なし |
| DNS の準備中とみなす 3 秒 | 同 :1137 | 実測 1〜3 秒 |
| 待ち受けの bind 5 回 × 300ms | 同 :1151-1152 | 記載なし |
| サービスの点検 60 秒 | `P/service/ProxyForegroundService.kt:280` | 通信量の保存と同じ間隔 |
| 自動停止 15 分 | 設定で off / 10 / 15 / 30 | `docs/DESIGN-DECISIONS.md:216-217` |

**実測**(条件は `docs/TESTING.md` と `docs/DESIGN-DECISIONS.md`)
- 60 本で約 122 → 5 スレッド(DESIGN-DECISIONS.md の 5 節)。
- 170 本同時で、128 本を処理、42 本を拒否し、あとに残りなし。720 接続で失敗 0。
- バッファの使い回しは効果が無く、削除した。約 1.5MB を常に持つだけだった。`allocateDirect` も Android では Java ヒープの外に出ない(同 7 節)。
- ハンドシェイク用バッファの早期解放で、メモリ使用量が減った。120 本で 8940KB → 7848KB。
- 一度もデータを流さない接続は、携帯会社が約 15 秒で切った(同 8 節)。この回線での値。
- 計測していないもの: 画面オフ 2 時間、電池の減り、Windows、複数台の PC、IPv6 での露出(`docs/TESTING.md` の Not measured)。電池の数値は推定(`docs/ARCHITECTURE.md:589-592`)。

**テスト**
- SOCKS5 と HTTP のハンドシェイク、電池、idle 判定などの単体テストがある。中継ループそのものの自動テストは見当たらない。実機は adb forward を使うスクリプトで確かめる(`scripts/usbtest.sh`)。

**安全性**
- アプリ本体が決まった外部サーバーへ出る処理は、読んだ範囲に無い。テスト用スクリプトは api.ipify.org を使う(`scripts/soaktest.sh:192`)。root は不要。

**自作の参考になる点**
- 参考になる点
  - 1 スレッドの Selector と「他のスレッドは channel に触らない」の規則。
  - 上限と idle を、実測から決めて理由を残すやり方。
  - ハンドシェイクを「足りなければ待つ」処理を純粋関数にすること(`P/net/Socks5Handshake.kt:54-60`)。
  - 正常終了の印による、異常終了の検出。
  - adb forward でのテスト。PC のネットワークを変えずに試せる。
  - 回線の喪失だけを試すなら、機内モードではなく `svc data disable`(`docs/TESTING.md` の Diagnostic shortcuts)。
- 避けること
  - IP が変わったのに onLost が来ない場合を見ないこと。IP を変える用途では問題になる。
  - 止められない `getAllByName` と、接続の時間切れで次のアドレスへ進まない設計。
  - 15 分での自動停止と、強制終了されたあと自動で戻らないこと。常時動かす用途には合わない。

**読んだ範囲**
- 通読: docs の ARCHITECTURE / DESIGN-DECISIONS / TESTING、README、`CellularBinder.kt`、`NioProxyServer.kt`、`ConnectionRelay.kt`、`Socks5Handshake.kt`、`ProxcellEngine.kt`、`ProxyForegroundService.kt`、`RunLedger.kt`、`DeathWatch.kt`、`IdleShutdownWatcher.kt`、`AndroidManifest.xml`、`soaktest.sh`、CI。
- 一部だけ: `usbtest.sh`、`idletest.sh`、`BatteryExemption.kt`。
- 読んでいない: `HttpProxyHandshake.kt`、`PeerTable.kt`、`LanScanner.kt`、`DeviceNameProbe.kt`、`SetupPages.kt`、`BatteryPolicy.kt`、`p2p/`、`bridge/`、テストの中身、Flutter の画面。

---

### heiher/socks5

C の SOCKS5 サーバー(hev-socks5-server)を Android アプリに包んだもの。**中継の本体は別リポジトリの C で、手元に無い。** ここで分かるのは外側だけ。

パスの略記: `J/` = `app/src/main/java/hev/socks5/`

- **基本**: https://github.com/heiher/socks5 、コミット `475cb520f85d81b87df030c4e4610e9674cae1c8`(2026-11-29)。約 1,490 行、ほとんど Java。LICENSE は MIT の文面。
- **本体の場所**: `.gitmodules` の https://github.com/heiher/hev-socks5-server 、コミット `e8fc78ce044f6888de1c71b80c5cc34cc1403b95`。手元のフォルダは空。スレッド、バッファ、期限、エラー処理、名前解決は未確認。
- **構成**: 設定ファイルを書き、JNI で C を起動するだけ(`J/Socks5Service.java:73-117`)。サービスは別プロセス(`AndroidManifest.xml:6`)。
- **IP の変更方法**: 無し。
- **モバイル回線への固定**: requestNetwork も bindSocket も使わない。出口の指定は、設定欄のインターフェイス名と送信元アドレス(`J/Socks5Service.java:91-93`)。既定は空(`J/Preferences.java:109-111`)。空のままなら OS の既定の回線に従うので、Wi-Fi がオンなら自宅回線へ出る(推測。本体は未確認)。モバイルのインターフェイス名は変わることがあり(5G-Proxy-Pro の文書に ccmni1 と ccmni2 の例)、名前での固定は壊れやすい(推測)。
- **中継**: workers 4、ポート 1080、待ち受けは `::`(`J/Preferences.java:39-61`)。タスクのスタックは 8192 固定(同 :159-161)。README では CONNECT、UDP ASSOCIATE、UDP を TCP に載せる拡張、IPv4/IPv6 に対応。
- **認証**: 既定は無し。README は「複数のユーザー」と書くが、アプリが書くのは 1 組だけ(`J/Socks5Service.java:98-103`)。
- **復帰**: START_STICKY で、強制終了されたら、OS がサービスを再起動する(同 :64-65)。端末の起動時は、前回動いていれば開始する(`J/ServiceReceiver.java:20-31`)。起動が成功したかは確認しない(`J/Socks5Service.java:110-112`)。停止は `System.exit(0)`(同 :125)。
- **テスト・実測**: 無し。
- **安全性**
  - 署名に使う鍵の管理に問題があり、配布 APK が作者のものだと署名だけでは確かめられない(悪用を避けるため、場所と詳細は省いた)。配布済みの APK の署名は確かめていない。
  - サービスが exported で、権限の指定が無い(`AndroidManifest.xml:6-7`)。端末内の他のアプリから停止や開始ができる。
  - 既定で全アドレスに、認証なしで開く。モバイル側に外から届く IPv6 があれば、外から使われうる(推測)。
- **自作の参考になる点**: 本体を使う候補にするなら、別リポジトリを読んでから決める。この APK をそのまま使うのは避ける。Network 単位の固定が必要なので、外側は再実装になる。
- **読んだ範囲**: Java 4 件、マニフェスト、ビルド設定、README、CI を通読。C の本体と画面の XML は読んでいない。

---

### spencerharmon/socks-tether

USB でつないだ PC のための、とても小さい SOCKS5 アプリ。用途は持ち主の形に最も近い。ただし、モバイル回線への固定と、ネットワークが変わったときの処理は無い。

パスの略記: `S/` = `app/src/main/kotlin/com/spencerharmon/sockstether/`

- **基本**: https://github.com/spencerharmon/socks-tether 、コミット `c587fed69d9a8142564033041d9aa49f41eb2ea7`(2026-11-07)。約 1,530 行。Kotlin。本体は 4 ファイルで約 600 行。バージョンは 0.1.0。MIT。
- **構成**: PC → USB テザリングのインターフェイス → 端末の SOCKS5 → 端末の既定の回線。PC から adb でサービスを開始、停止する(`S/ProxyService.kt:16-19`)。
- **IP の変更方法**: 無し。
- **モバイル回線への固定**: 無し。ソケットをそのまま作り、OS の既定の回線に任せる(`S/Socks5Server.kt:31-32, 150, 219-220`)。名前解決も `InetAddress.getAllByName`(同 :297)。**端末の Wi-Fi がオンなら、自宅回線から出る。** README は「端末の通常のデータ接続を使う」と書くだけで、この点に触れていない。
- **中継の構成**
  - ブロッキング。TCP 1 本に 2 スレッド(同 :190-194)、UDP は 1 組に 3 スレッド(同 :229-284)。上限は無い(同 :43)。
  - バッファは 32KB×2(同 :365)。UDP は 64KB×2(同 :366)。
  - 半閉じは相手へ伝える(同 :206)。
  - 期限: ハンドシェイク 15 秒、接続 10 秒(同 :363-364)。中継が始まると期限なし(同 :183)。keepalive は入れるが、間隔は OS の既定のまま(同 :113, 181)。切断が通知されないままネットワークが切れると、スレッドが長く残る(推測)。
  - 宛先が複数あるとき、失敗した同じ Socket で次を試す(同 :150, 161-175)。Java では失敗した Socket は閉じられるので、2 つ目以降は通らない可能性が高い(推測)。
  - UDP は、クライアントからの受信ループの中で名前解決をする(同 :239-243)。遅い DNS がその組の UDP を止める。
- **待ち受けの守り**: 全アドレスで待ち受け、受けた時点で選ぶ。許すのは `rndis` `usb` `ncm` `eth` で始まるインターフェイスと同じサブネットの IPv4、または loopback(`S/SourceFilter.kt:13-36`)。adb forward でもそのまま使える。認証は無いので、端末内の他のアプリも使える。
- **復帰**: START_NOT_STICKY(`S/ProxyService.kt:60`)。ネットワークの監視も、自動の再開も無い。動いている間だけ wakelock を持つ(同 :51-55)。
- **前景サービスの型**: targetSdk を 33 にし、型の宣言を避けている(`app/build.gradle.kts:13-15`)。
- **テスト**: loopback で CONNECT、UDP、拒否、サブネット判定を試す単体テスト 9 件。実測値は無い。
- **安全性**: 外部への決まった通信先は無い。サービスは exported で、他のアプリからも開始、停止ができる(`AndroidManifest.xml:23-28`)。
- **自作の参考になる点**
  - 参考になる点: インターフェイス名とサブネットでクライアントを選ぶ方法。adb だけで開始、停止できること。小ささ。
  - 避けること: 回線の固定が無いこと。上限の無いスレッド。中継中の期限が無いこと。
- **読んだ範囲**: Kotlin 4 件、テスト、マニフェスト、ビルド設定、README を通読。gradle の補助ファイルは読んでいない。

---

## 4 件に共通して分かったこと

1. **onLost と onAvailable だけでは足りない。** IP の変化には、Network ごと変わる、同じ Network で IP アドレスだけ変わる、通信会社側だけ変わる、の 3 通りがある。全部を見ているのは 5G-Proxy-Pro だけ。
2. **requestNetwork は放さずに持ち続ける。** 固定をしている 2 件が、別々に同じ結論に達した。ただし、通知なしに無効になる例が 1 件ある(`SVC:435-451`)。
3. **ネットワークを失ったときの動きは 2 件で逆。** 5G-Proxy-Pro は切らずに待つ。proxcell はすぐ切る。前者は「すぐ再接続されて全部失敗する」、後者は「固まったまま待たされる」を理由にしている。
4. **wakelock の判断も逆。** 5G-Proxy-Pro は常に持つ。proxcell は取らない。長時間の比較の実測は、どちらにも無い。
5. **固定をする 2 件は、どちらも定期確認を併用している。** 通知が来ない場面(Wi-Fi の待ち受けの消滅、テザリングの停止、携帯会社側の変更)を補うために使っている。
6. **Pixel 8 + povo での値は、自分で計測する必要がある。** 例: DNS が使えるまでの時間、無通信の接続が切られる秒数、同じ Network のまま IP が変わるか。
