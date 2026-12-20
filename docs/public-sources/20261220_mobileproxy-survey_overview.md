# GitHub のモバイルプロキシ実装 56 件の調査まとめ

調査日: 2026-12-20。設計の決定は書かない。分かった事実と、まだ分からないことだけを書く。

- 確かめ方: ソースを読んだだけ。ビルド・実行・実機の確認は 1 件もしていない。
- 履歴は最新の 1 コミットだけを見た。失敗の経緯は、コメントと文書に残っているものだけ。
- 探し方は GitHub の検索とトピック。網羅ではない。
- この文書の `ファイル:行` は、各リポジトリのルートから。URL と読んだコミットは詳細記録にある。

## 結論

1. **そのまま使える完成品は見つからなかった。** 「Rust の制御 + 複数の Android + 漏れない固定 + 復帰まで確かめる再接続」を全部備えたものは無い。
2. **機能ごとに参考になる実装はある。** 下の「機能ごとの参考実装」を参照。
3. **何秒切れば IP が変わるかは、公開情報からは決められない。** 実装の値は 0.5〜60 秒とばらばら。切る長さを変えて計測した記録は 1 件しか見つからず、端末も回線も違う。
4. **自宅回線への漏れは、多くの実装にある。** 固定するコマンドを呼んでいても、失敗したときの扱いで漏れる。
5. **導入してはいけないものがある。** 下の「使ってはいけないもの」を参照。

## 機能ごとの参考実装

| 機能 | 参考実装 | 何がよいか | 詳細 |
|---|---|---|---|
| APK なしで端末側を動かす | scrcpy | `/data/local/tmp` に置いて `app_process` で起動 | G |
| 同上(プロキシでの例) | Proxy-4GMobile | adb で Go の実行ファイルを送る。ネットワークの固定と認証は無いので、形だけ参考 | A |
| 後始末 | scrcpy `CleanUp.java:187-222` | 別プロセスが標準入力の終わりを待ち、設定を戻す | G |
| 端末の抜き差しの検出 | gnirehtet | `host:track-devices` で通知を受ける。PC 側から adb で制御する 12 件(A)は、どれも使っていない | G |
| つながったことの確認 | scrcpy `app/src/server.c:493-510` | adb 越しの接続は成功を信用せず、1 バイト読む | G |
| ネットワークの変化の検出 | 5G-Proxy-Pro | 変化を 4 通りに分ける。失敗の記録が最も多い | B |
| 使ってよいネットワークかの判定 | cellular-proxy-bridge `NetworkMonitor.java:108-133` | 能力とブロック状態が揃うまで使わない | D |
| 状態の管理 | MariusTu/MobileProxy | イベント → スレッド 1 本 → `reconcile()` | D |
| 軽い中継 | proxcell | スレッド 1 本の Selector。上限を実測で決めている | B |
| 再接続と復帰 | ProxyHub `agent.py:241-246`、`hub.py:200-222` | 起動時に機内モードを解除する。番号で二重実行を防ぐ | E |
| 切断と復帰の待機方法 | Proxari `IpRotationCoordinator.kt:265-277` | 期限つきのイベントで待つ。ただし時間切れのとき、回線を復帰させる処理を飛ばす欠陥がある | C |
| 出口の故障の判定 | hxmy-proxy `EgressHealth.kt:28-50` | 失敗の回数ではなく、失敗した宛先の種類の数で見る | E |
| 複数台の入れ替え | phone-ip-rotator、mobile-proxy-daemon | 準備済みへ先に移る。1 台ずつ、他に使える回線があるときだけ外す | A・F |
| 通知と確認の併用 | openvohive | 通知を合図に状態を問い合わせ直す。15 秒ごとの確認も残す | F |
| IP が変わる時間の計測方法 | stepanic、mobile-proxy-tester | 境目を探してから余裕を追加する。1 件ごとに記録する | D・G |

## 横に見て分かったこと

### IP を変えるための時間

- 切っておく時間の例: mobile-proxy-farm 0.5 → 1 → 4 秒、ProxyHub 5 秒、android-ip-rotator-adb 7 秒、forproxyband 10 秒 → 60 秒、AndroProxy 30 秒。
- stepanic の実測(iPhone 15 Pro、クロアチアの Telemach): 20・32・61・61 秒は 4 回とも同じ IP。約 64 秒以上は 7 回とも新しい IP(`docs/2026-10-01-ios-ip-rotation.md`)。
- この記録では、IP が同じときは端末の私設 IP も同じだった。povo でも成り立つなら、外部に問い合わせずに手がかりを得られる。
- `settings put global airplane_mode_on` だけでは無線が切れない、という記録がある。`cmd connectivity airplane-mode` は動いたとある(android-ip-rotator-adb `core/rotator.py:104-108`)。

### 漏れ方

| 漏れ方 | 例 |
|---|---|
| 初めから固定していない | Proxy-4GMobile、hect0x7、proxidize、socks-tether、minjaedevs |
| 固定の失敗を握りつぶす、または普通の経路へフォールバックする | tetherless `CellularNetwork.kt:50-58`、stepanic `HttpProxyHandler.kt:85-103`、AndroProxy `gateway.py:329-331` |
| 名前解決だけ自宅の DNS へ出る | opa-lte2proxy `src/socks5.rs:216`、modemproxy `proxy/generator.py:86-90` |
| 回線ごとの経路表に「届かない」の行が無い | モデムを束ねる実装(F)すべて |

Android で固定できないとき拒否する例は、SocksBypass、cellular-proxy-bridge、CellSocks、LTE_Proxy、MariusTu。SocksBypass には、漏れないことを確かめるテストもある。

### 再接続でよくある失敗

- **回線を切ったまま残る。** Proxy-4GMobile、phone-ip-rotator、Proxari、CellularProxy で、途中の失敗や時間切れのときに起こりうる(コードの読み)。
- **失敗や同じ IP を「成功」と返す。** opa-lte2proxy、Proxy-4GMobile。
- **通信断を「IP が変わった」とみなす。** rotating-proxy-5g `rotate_proxy.sh:45-49`。
- **ネットワークが消えたのに通知が来ない端末がある。** Huawei の EMUI は、通知なしに利用権を取り上げる(phone-proxy-app `CellularBinder.kt:121-133`)。5G-Proxy-Pro も同じ種類の問題に、60 秒ごとの再要求で対処している。
- **古い接続のクローズ処理で、新しい回線が遅くなる。** 5G-Proxy-Pro の記録では、普通に閉じると残った接続の再送で帯域が埋まった。全部を強制切断すると、今度は末尾が欠けた。今は正常終了と異常終了でクローズ処理を分けている。

### SIM・eSIM の選択と切り替え

| 実装 | できること | できないこと |
|---|---|---|
| CellSocks-Gateway(Android) | 有効な SIM の一覧から 1 つ選び、その SIM のネットワークを要求する(`CellularNetworkManager.kt:76-91`、`GatewayScreen.kt:1070-1160`)。Android 11 以上 | 動作中の変更。無効な eSIM を有効にすること |
| NetBridgePro(Android) | 有効な SIM の一覧を読む(`PhoneNet.kt:50-76`) | 出口の SIM の指定 |
| openvohive(モデム) | 登録済みの eSIM を切り替え、その後の復帰まで面倒を見る(`internal/esim/manager.go:2092-2240`) | Android |
| ProxyFarm(モデム) | `lpac` で eSIM の一覧・有効化・無効化・書き込み(`backend/internal/esim/lpac.go:143-200`) | Android |

- 56 件を SIM と eSIM 関連の API 名で検索した結果。**Android で、登録済みの eSIM を有効・無効にする実装は無い。**
- Android の仕様は [primitives](20261220_mobileproxy-design_android-adb-primitives.md) の P13〜P16。shell の権限で切り替えられる見込みはあるが、実機では試していない。

### iPhone 対応

| 実装 | できること | 制約 |
|---|---|---|
| SocksBypass | SOCKS5。USB は go-ios の `ios forward` | モバイル回線に固定しない。背面で動かすため無音の音声を流し続ける。IP を変える機能は無い(`README.md:6-9`、`:128`、`:223-243`) |
| stepanic | HTTP。IP の再接続もある | 機内モードは利用者が作るショートカット経由。アプリを前面に出し、画面をつけたままにする必要がある。固定に失敗すると自宅回線へ出うる(`README.md:205-224`) |

### ほとんど、またはまったく見つからなかったもの

- 再接続の前に、使用中の接続が終わるのを待つ設計。見つかったのは CellularProxy だけ(最大 15 秒、コードに固定)。端末 1 台の中の話で、複数台の入れ替えとは結びついていない。
- 「最低何台は残す」を設定で決められる設計。モデムの 9 件では無いと確認した。他の組の記録にも出てこない。
- shell 権限のプロセスが、APK なしでモバイル回線を要求して持ち続ける設計。**自作の前提になりうるのに、前例が無い。**

### 待ち時間をゼロにできるか

- ネットワークの喪失と復帰、端末の抜き差しは、通知で受け取れる。
- 通信会社の出口だけが変わった場合は、端末に通知が来ない。外部に問い合わせて確かめるしかない。
- 通知が来ない端末の記録があるため、通知だけに頼る設計には危険がある。よくできた実装は、保険の確認も残している。
- 「何秒切るか」は回線しだい。設定値として外から入れる対象になる。

## 使ってはいけないもの

| 対象 | 理由 |
|---|---|
| mobile-proxy-node | 導入スクリプトが**作者の鍵を端末に登録し、端末のシェルに入れるようにする**。端末の鍵と機種名も作者へ送る(`setup-immortal-node.sh:111-137`) |
| saugatsigdelyt-sys/mobileproxy | proxidize の複製。Play プロテクトを切るよう勧める |
| proxidize-android | 待ち受けが全アドレスで、管理パスワードが固定。非商用限定 |
| NetBridgePro | SOCKS4 で認証を素通りできる。adb を第三者の配布元から、検証なしで取得する |
| proxyrack、forproxyband | 第三者の通信を自分の回線に流す仕組みを持つ(proxyrack は任意で、既定はオフ) |
| heiher/socks5 の配布 APK | 署名の鍵の管理に問題があり、作者のものだと署名だけでは確かめられない |
| MobileProxyBackend | エンドポイントに認証が無く、誰でも端末を登録できる |

Proxy-4GMobile、DroidExit、minjaedevs、stepanic も、既定では認証なしで広く待ち受ける。試すなら注意がいる。

### コードを流用できない、または条件が付くもの

- ライセンスの記載なし: CellularProxy、phone-proxy-app、forproxyband、proxyrack ほか。仕組みを参考にするだけにする。
- GPL / AGPL: opa-lte2proxy、CellSocks-Gateway、hxmy-proxy。流用すると、自作側にも公開の条件が及ぶ。
- 非商用限定: openvohive、proxidize-android。
- MIT / Apache-2.0: scrcpy、5G-Proxy-Pro、proxcell、Proxari、ProxyHub、mobile-proxy-farm、mobile-proxy-daemon、MariusTu/MobileProxy、cellular-proxy-bridge ほか。

## 全件の一覧

評価: ◎ 設計の前に読み返す価値が高い / ○ 一部が参考になる / △ 得るものが少ない、または避ける例 / × 使わない

### A. PC 側から adb で制御(12 件)→ [詳細](20261220_mobileproxy-survey_a-adb-controllers.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| my4playstation/mobile-proxy-farm | ◎ | USB テザリングで複数台。A の中で唯一、漏れをコードで防ぐ |
| dznpev/Proxy-4GMobile | ◎ | 端末側の形が構想に最も近い。1 台専用で、固定と認証が無い |
| ujanchakraborty/phone-ip-rotator | ○ | データのオン・オフから始め、だめなら機内モード |
| naufalmng/opa-lte2proxy | ○ | Rust。1 台用。名前解決が漏れる |
| Nuulz/android-ip-rotator-adb | ○ | 機内モードのコマンドごとの成否の記録 |
| patriciojlg/tinyproxy-manager | △ | プロキシ越しの健康確認だけ参考 |
| vanishedboi-netizen/AndroidAirplaneToggle_withIPRenewCheker | △ | 端末上のボタン |
| androchini44-design/android-adb-lte-proxy | △ | 避ける例。計測する経路を間違えている |
| erladitia14/AndroProxy | △ | 避ける例。固定に失敗すると自宅回線へフォールバックする |
| prescience-data/4g-rotator | △ | 合図が外部のクラウドを通る |
| noQuli/hotspot-ip-rotation | △ | 手順書だけ |
| wiz64/android-rotating-proxy-auto | △ | 合図用の小さなサーバーだけ |

### B. 端末側のプロキシ本体(4 件)→ [詳細](20261220_mobileproxy-survey_b-phone-engines.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| tokyoxpa3/5G-Proxy-Pro | ◎ | 失敗と対処の記録が最も豊富。スレッドは約 205 本と重い |
| nibbl4/proxcell | ◎ | 軽い。IP だけが変わった場合を見ていない |
| spencerharmon/socks-tether | △ | 固定が無い |
| heiher/socks5 | × | 署名鍵が公開されている。C の本体は別リポジトリで未読 |

### C. 端末の中で再接続を管理(2 件)→ [詳細](20261220_mobileproxy-survey_c-on-device-rotation.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| linusxiong/CellularProxy | ○ | 状態機械の参考になる。使用中の接続を待つ。ただし 1 秒ごとに動く。流用は不可 |
| ghaylansaada/proxari | ○ | 喪失と復帰をイベントで待つ。時間切れの後始末に欠陥 |

### D. 端末側だけの小さなプロキシ(10 件)→ [詳細](20261220_mobileproxy-survey_d-phone-proxies.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| wulliwui/cellular-proxy-bridge | ◎ | ネットワークの判定が最も丁寧 |
| MariusTu/MobileProxy | ◎ | 小さく、状態の管理が整っている |
| stepanic/mobile-phone-proxy | ○ | IP が変わる時間の実測がある。固定の失敗で漏れる |
| Nanako0129/SocksBypass | ○ | 漏れないことのテストがある |
| wadn2008/CellSocks-Gateway | ○ | スレッドの上限で固まった記録。GPL |
| TheKevinWang/LTE_Proxy | ○ | 喪失で閉じ、復帰で再開 |
| seeeeeeong/tetherless | ○ | 速度の記録。固定の失敗で漏れる |
| hect0x7/android-proxy-server | △ | 固定なし。adb forward と両立しない |
| proxidize/proxidize-android | × | IP を変える機能は公開コードに無い |
| saugatsigdelyt-sys/mobileproxy | × | 上の複製 |

### E. 中継サーバーと端末群(12 件)→ [詳細](20261220_mobileproxy-survey_e-relay-and-fleet.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| YannKdev/ProxyHub | ◎ | 再接続と復帰が最も丁寧。root が必要で固定は無い |
| wresource/hxmy-proxy | ○ | 故障の判定が実測にもとづく。AGPL |
| neboyang/phone-proxy-app | ○ | エンドポイント 1 つで端末を選ぶ形。流用は不可 |
| forproxyband/android-proxy-app | ○ | 失敗の記録は豊富。導入はしない |
| t0saki/DroidExit | ○ | 固定のやり方だけ参考。既定は認証なし |
| makssest06-alt/open-mobile-proxy | △ | 認証に不備があり、通信の順序が崩れうる |
| minjaedevs/mobile_proxy_android | △ | 固定なし、既定は認証なし |
| vyvanhungbg/MobileProxyBackend | × | ビルドできず、認証なし |
| proxyrack/mobile-proxy-android | × | 商用の回線貸し |
| arificialanamika/mobile-proxy-node | × | 作者が端末に入れる |
| jajco84/mobileproxy | 対象外 | 通信を覗くデバッグ用 |
| zhangyi1438/mobileProxyManager | 対象外 | 端末内のポート監視 |

### F. モデムとドングル(9 件)→ [詳細](20261220_mobileproxy-survey_f-modems.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| openvohive/openvohive | ◎ | イベント駆動の設計の参考になる。プロキシ機能は無い。非商用限定 |
| tohfaakib/mobile-proxy-daemon | ◎ | 1 台ずつ再接続するキュー |
| fabianodebei/modemproxy | ○ | 点数で再起動を抑える。DNS の失敗の記録 |
| d4n5h/ProxyFarm | ○ | 差し込み位置の固定。ほぼ全台を同時に再接続する |
| vitovt/Raspberry3Proxy | ○ | 差し込み位置とインターフェイスでのバインド |
| androchini44-design/huawei-hilink-lte-proxy | △ | Huawei の API の例 |
| IsNaRm/4GModem-MobileProxy-Configurator | △ | ネットワークの種類を往復させる方法 |
| evairo176/rotating-proxy-5g | △ | 通信断を成功とみなす |
| paulcjh/rpi-lte-proxy | △ | 134 行だけ |

### G. adb の基盤技術と周辺(7 件)→ [詳細](20261220_mobileproxy-survey_g-adb-foundation.md)

| リポジトリ | 評価 | 一言 |
|---|---|---|
| Genymobile/scrcpy | ◎ | APK なしの起動と後始末の参考になる |
| Genymobile/gnirehtet | ○ | 抜き差しの通知、流量の調整。保守は停滞 |
| quanticdata-io/mobile-proxy-tester | ○ | 計測の下敷き。時計の始め方は直す |
| nth-zik/cb-pro-proxy | △ | 世代番号だけ参考 |
| lytkuh/NetBridgePro | × | 認証の素通り |
| TheGP/4g-proxies-providers | 対象外 | 業者の一覧 |
| lester-01/proxyhut | 対象外 | 中身なし |

## 実機で確かめること

2〜5 は Pixel 8a + povo で確認済み(`docs/measurements/20261220_mobileproxy-design_pixel8a-rotation.md`)。2 はつながったまま。3 は機内モードで 0 秒。4 はデータだけでは足りない。5 は、端末側の IP が同じでも外の IPv4 は変わりうる。

公開情報では答えが出なかったもの。上ほど、自作の形を大きく左右する。

1. ~~Pixel 8 で、shell 権限のプロセスがモバイル回線を要求し、持ち続けられるか。~~ Pixel 8a で確認済み(`docs/measurements/20261220_mobileproxy-design_pixel8a-net-hold.md`)。
2. 機内モードの間も、USB の adb がつながったままか。A の実装はこれを前提にしているが、根拠は書いていない。
3. **回線ごとに**、何秒切れば IP が変わるか。0 秒から 90 秒程度まで計測する。
4. データのオン・オフだけで IP が変わるか。機内モードが必要か。
5. IP が変わらなかったとき、端末の私設 IP も同じままか。
6. IP だけが変わったとき、Pixel 8 にはどの通知が来るか。
7. shell 権限のプロセスから、登録済みの eSIM を切り替えられるか。切り替えに何秒かかるか。
8. 有効な 2 枚の eSIM で、同時にデータ通信できるか。できなければ、既定のデータ SIM を替えながら使うことになる。

## 調査の限界

- 5G-Proxy-Pro などの「実測」は作者の記録で、こちらでは再現していない。
- heiher/socks5 の本体(`hev-socks5-server`)、proxyrack と proxidize のバイナリ、forproxyband のサーバー側は読めていない。
- 主要な指摘(mobile-proxy-node の鍵の登録、ProxyHub の復旧、5G-Proxy-Pro のクローズ処理など)は原文と照合した。すべての行番号を照合したわけではない。
- 以前の浅い調査 [github-mobile-proxy-survey](20261220_mobileproxy-design_github-mobile-proxy-survey.md) と食い違う所は、この文書と詳細記録が正しい。
- 最初に見た 5 件(AppBox など)は別の記録 [reference-oss-review](20261220_mobileproxy-design_reference-oss-review.md) にあり、56 件には含めていない。
