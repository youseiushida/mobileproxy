# mobileproxy を使うソフトウェアを作る人へ

mobileproxy(実行ファイルは `mpxd`)は、USB でつないだスマホのモバイル回線を、HTTP / SOCKS5 プロキシとして提供する。1 つの回線(line)が 1 台のスマホで、同時に持つ IP は 1 組(IPv4 と IPv6)。

この文書の `<...>` は、運用者からもらう値に置き換える。**認証情報をソースコード、ログ、エラー表示に出さないこと。** 環境変数などから渡す。

## 接続先

| 用途 | 既定の見本での場所 | 認証 |
|---|---|---|
| HTTP プロキシ | `http://127.0.0.1:8080` | ユーザー名 `<利用者>-line-<回線>`、パスワード |
| SOCKS5 プロキシ | `127.0.0.1:1080` | 同上 |
| 管理 API | `http://127.0.0.1:8081` | `Authorization: Bearer <api_token>` |

プロキシの例: `http://alice-line-povo:<パスワード>@127.0.0.1:8080`

- ユーザー名の `<回線>` で、どのスマホから出るかが決まる。プロキシリストは、回線ごとに 1 行作る。
- 迷ったら HTTP プロキシを使う。ブラウザには、SOCKS5 の認証に対応しないものがある。
- SOCKS5 を使うなら、名前の解決もプロキシに任せる設定(`socks5h` など)にする。
- 運べるのは TCP だけ。UDP、HTTP/3、WebRTC は通らない。ブラウザでは、プロキシを通らない UDP の通信から自宅の IP が漏れないように、WebRTC を切る。
- `127.0.0.1` や `192.168.x.x` などの内側のアドレスへは、つなげない。

## プロキシが断るとき

使えない回線を、別の回線に勝手に替えることはない。HTTP プロキシは理由を `X-Mproxy-Error` に入れて返す。

| 番号 | 理由 | すること |
|---|---|---|
| 407 | `authentication_required` | 設定の誤り。やり直さない |
| 502 | `unknown_line` | 回線名の誤り。やり直さない |
| 502 | `line_disabled` | 運用者が止めている。別の回線を使うか、止まる |
| 502 | `line_not_ready` | IP の変更中か、回線が無い。`ready` になるのを待つ(下を参照) |
| 502 | `too_many_connections` | 自分の接続を減らす |
| 502 | `no_network`、`phone_lost` | 回線が切れた。`ready` になるのを待つ |
| 502 | `dns_failed`、`connection_refused`、`host_unreachable`、`connect_timeout` | 宛先の側の問題のことが多い |
| 403 | `destination_denied` | 内側のアドレス宛て。やり直さない |
| 400 | `bad_request` | 要求の形の誤り |

- `https://` の宛先では、CONNECT への返事になる。使うライブラリが番号やヘッダーを見せないことがある。そのときは `GET /lines/{id}` で回線の状態を見る。
- 宛先につながるまで最長 20 秒待つ(見本の設定)。クライアントの接続の期限は、それより長くする。
- **IP が変わるとき、その回線の接続はすべて強制切断される。** 途中で切れた応答を、完了として扱わない。

## 管理 API

| 操作 | 返事 |
|---|---|
| `GET /lines` | `{"lines":[回線, ...]}` |
| `GET /lines/{id}` | 回線 |
| `POST /lines/{id}/rotate` | 202 `{"operation":番号,"joined":false}`。すでに変更中なら、その操作の番号と `"joined":true` |
| `GET /events?after=N` | `{"truncated":false,"events":[出来事, ...]}`。`after` を省くと、残っている全部 |
| `GET /events` に `Accept: text/event-stream` | 残っている出来事の後、新しいものを流し続ける(SSE)。`Last-Event-ID` で続きから |

回線の例:

```json
{"id":"povo","state":"ready","enabled":true,"connections":3,
 "ip":{"ipv4":"203.0.113.5","ipv6":"2001:db8::1"},
 "learned":{"method":"airplane","hold_ms":0}}
```

使えるのは、`enabled` が `true` で `state` が `ready` のときだけ。ほかの `state` は、準備中か変更中。

断るとき: 401 `unauthorized`、404 `unknown_line`、409 `line_not_ready`(変えられる状態でない)、409 `too_few_ready`(残す回線の数を割る)。中身は `{"error":"理由"}`。

## IP を変える手順

決めた秒数だけ待つのではなく、終わったという知らせを待つ。

1. 自分の処理を終え、その回線の接続を閉じる。
2. `POST /lines/{id}/rotate`。返事の `operation` を控える。
3. `GET /events` を SSE で開く。`Last-Event-ID` は付けない。先に終わっていても、残っている出来事から見つかる。
4. `type` が `rotation_finished` で、`operation` が同じものが来るまで読む。普通は 5 秒以内。期限は 15 分程度にする(方法を自動で探している間は長くかかる)。
5. `result` を見る。

| `result` | 意味 | すること |
|---|---|---|
| `changed` | 直前の IP から変わった。すぐ使える | `GET /lines/{id}` で新しい IP を見る |
| `unchanged` | 全部の方法を試したが変わらなかった。回線は使える | 同じ IP で続けるか、止めるかを決める |
| `failed` | 途中で続けられなくなった。変わったかは分からない | `state` が `ready` に戻るのを待ち、IP を見る |

- `changed` は「直前と違う」という意味だけ。**以前に使った IP がまた来ることはある。** 避けたいなら、使った IP をクライアント側で記録して比べる。IPv6 は先頭 64 ビットで比べる。
- `ready` になるのを待つときは、SSE で `type` が `state`、`state` が `ready` の出来事を待つ。待ち始める前に `GET /lines/{id}` を見て、すでに `ready` なら待たない。

## 指示していないのに IP が変わることがある

通信会社の都合で、回線を切らなくても変わることがある。出来事では `{"type":"ip_changed","cause":"unrequested","line":...,"old":{...},"new":{...}}` になる。知らせが来るのは変わった瞬間ではなく、mpxd が次に確認したとき(見本の設定では、使用中に約 60 秒ごと)。同じ IP であることが大事な処理では、終わった後にもう一度 `GET /lines/{id}` で確かめる。

## 複数のクライアントで使うとき

- 同じ回線を使うクライアントは、同じ IP と速度(実測で約 30 Mbps)を分け合う。誰かが `rotate` すると、全員の接続が切れる。
- mpxd は順番待ちも、占有の管理もしない。1 人ずつ別の IP を使わせるなら、「借りる → 使う → 接続を閉じる → rotate → 次へ」の管理をクライアント側に作る。同じ回線を 2 つのクライアントに同時に貸さない。
- `rotate` をしてよいのは、その回線を借りている 1 つだけにする。
