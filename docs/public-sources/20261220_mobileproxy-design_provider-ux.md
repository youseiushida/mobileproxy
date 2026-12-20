# 大手プロキシ業者の使い方(UX)

閲覧日: 2026-12-20。各社の公開文書を読んだだけで、契約も実際の利用もしていない。
「検索結果のみ」と書いたものは、検索の要約で見ただけで、原文は確かめていない。

| 記号 | 業者 | 分かったこと | 資料 |
|---|---|---|---|
| U1 | DataImpulse | ホストは `gw.dataimpulse.com`、ポートは HTTPS 823 / SOCKS5 824。ユーザー名に `login__cr.au;sessid.123` のように条件を書く。同じ `sessid` なら平均 30 分は同じ IP。IP が落ちると**自動で別の IP に替わる** | [Session ID](https://docs.dataimpulse.com/proxies/parameters/session-id) |
| U2 | Oxylabs(モバイル) | `customer-USERNAME-cc-DE-sessid-abcd1234-sesstime-7`。`sessid` は IP が落ちると自動で替わる。`sessid_oneip` は替えずに **HTTP 502 で拒否する** | [Session control](https://developers.oxylabs.io/products/proxies/mobile-proxies/session-control) |
| U3 | Bright Data | `brd-customer-<id>-zone-<zone>-session-mystring12345`。5 分使わないと別の IP になる。`-const` を付けると、替えずに **HTTP 502 で拒否する** | [Rotate IPs](https://docs.brightdata.com/api-reference/proxy/rotate_ips.md) |
| U4 | IPRoyal(モバイル) | IP の変更は `POST https://apid.iproyal.com/v1/reseller/orders/4g/rotate-ip/{key}`。認証は `X-Access-Token` ヘッダー。応答の形は書かれていない | [API](https://docs.iproyal.com/proxies/mobile/api/proxies) |
| U5 | IPRoyal(モバイル) | 端末を占有する型と、要求ごとに IP が替わる型の 2 種類がある。占有型には変更の最短間隔がある(3〜6 分)。検索結果のみ | [Mobile](https://docs.iproyal.com/proxies/mobile/) |
| U6 | MobileProxy.Space | IP の変更は `GET https://changeip.mobileproxy.space/?proxy_key=…`。応答に `new_ip` がある。現在の IP は別の API で取る | [API](https://mobileproxy.github.io/api-docs/) |
| U7 | Illusory | IP の変更に GET のリンクと POST の 2 種類。GET は鍵が URL に出るので安全性が落ちる、と自ら注意している。コマンドを受け付けた時点で 202 を返す | [Change IP link](https://www.illusory.io/docs/api-reference/proxies/proxy-change-ip-link) |
| U8 | Proxidize | 占有型は、回転用の URL、自動で替える間隔、IP の記録の表示がある。検索結果のみ(見つけたページは移転済みで読めなかった) | [Help](https://help.proxidize.com/) |

## 横に見て分かったこと

- プロキシ本体は、どこも「ホスト:ポート + ユーザー名:パスワード」。回線や IP の条件は、**ユーザー名に追記する**形が 3 社で共通。書き方(区切り文字と名前)は各社で違い、標準は無い。
- 使い方は 2 つの型に分かれる。
  - **大きな在庫から選ぶ型**(U1〜U3): 回線は意識させない。別の `session` の値にすると別の IP になる。
  - **端末を占有する型**(U4〜U8): 決まった回線を使い続け、IP は API かリンクで変える。
- 指定した IP が使えないとき、自動で別の IP に替えるか、502 で拒否するかを利用者が選べるのが 2 社(U2・U3)。
- **IP が勝手に替わったことを、WebSocket や webhook で知らせる仕組みは、読んだ文書には無かった。** 確かめたのは上のページだけで、各社の全文書ではない。
