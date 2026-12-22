# 仮説: 回線の再接続と出口

P の番号は `docs/public-sources/20261220_mobileproxy-design_android-adb-primitives.md`。F の番号は `docs/public-sources/20261220_mobileproxy-design_github-mobile-proxy-survey.md`。どれも Pixel 8 では未検証。

| 記号 | 仮説 | 根拠 |
|---|---|---|
| H1 | shell 権限の `app_process` から、モバイル回線のコールバックと無線の状態を受け取り続けられ、`requestNetwork` でネットワークを保持できる | P2・P3・P6・P12・F1、`docs/public-sources/20261220_mobileproxy-design_reference-oss-review.md` の scrcpy |
| H2 | 同じプロセスで `bindSocket` すれば、Wi-Fi がオンでも出口はモバイル回線になる（常時接続の VPN が無い場合） | P5・F7・F8 |
| H3 | 「`onLost`」と「`STATE_POWER_OFF`」の両方を待てば、切断を確認してから再接続できる。ただし新しい IP を得るには、切れた後にさらに保つ時間が必要な場合がある | P1・P4・P6・F2 |
| H4 | **Pixel 8a + povo では否定。** モバイルデータだけの切り替えでは、30 秒まで切っても IP は変わらなかった。ほかの回線では変わることがある | P7・F3、`docs/measurements/20261220_mobileproxy-design_pixel8a-rotation.md` |
| H5 | adb の制御ストリームが切れると端末側のプロセスは EOF を受け取り、取り残されずに終了できる。**条件つきで成立**: SIGHUP を無視させる必要がある。adb サーバーだけが止まった場合は、次につながるまで届かない | P9・P17、同上の scrcpy、`docs/measurements/20261221_mobileproxy-implementation_end-to-end.md` |
| H6 | adb の 1 ストリーム 1 パケットの制約は、モバイル回線の速度では律速にならない。31〜35 Mbps までは出た。それが回線の上限か adb の上限かは未確認 | P10、`docs/measurements/20261221_mobileproxy-implementation_end-to-end.md` |
| H7 | **否定。** 「端末側の IP が変わらなければ、出口の IP も変わっていない」は成り立たない。逆の「端末側の IP が変われば、出口の IP も変わる」は 26 回中 26 回成り立った | `docs/measurements/20261220_mobileproxy-design_pixel8a-rotation.md` |
| H8 | IP が変わるのに必要な「方法」と「切っておく時間」の組み合わせは、回線ごとに決まっていて、しばらくは大きく動かない | `docs/public-sources/20261220_mobileproxy-survey_d-phone-proxies.md` の stepanic の実測(機内モードで約 64 秒)、`docs/measurements/20261220_mobileproxy-design_pixel8a-rotation.md`(機内モードで 0 秒) |
| H9 | グローバル IPv4 は、回線を切らなくても、通信が空くと変わることがある。通信会社側の割り当てが時間で消えるため | `docs/measurements/20261220_mobileproxy-design_pixel8a-rotation.md` |
| H10 | DSDS の端末では、同時に通信できる SIM は 1 つだけ。Pixel 8a + au + povo では、データ用でない SIM を指定した要求は 15 秒待っても満たされなかった | `docs/measurements/20261222_mobileproxy-dual-sim_pixel8a-au-povo.md` |
| H11 | SIM の切り替えは「使いたい SIM のデータをオンにする」だけで起こせ、回線の喪失と取得の通知だけで進行を追える。所要時間は機内モードでの IP の変更と同じ程度(約 4.5 秒) | 同上 |
| H12 | SIM を切り替えて戻しても、その SIM の IPv6 は変わらない。SIM の切り替えは IP を変える方法として使えない | 同上 |
| H13 | 保存されているが有効でない eSIM へも、shell 権限で切り替えられる。完了は SIM の一覧の変化の通知で分かる。所要時間は約 10 秒 | `docs/measurements/20261222_mobileproxy-dual-sim_pixel8a-esim-switch.md` |
| H14 | データ用の SIM を確実に替えるには、「その SIM のデータをオンにする」と「データ用の SIM にする」の両方が必要 | 同上、`docs/measurements/20261222_mobileproxy-dual-sim_pixel8a-au-povo.md` |
