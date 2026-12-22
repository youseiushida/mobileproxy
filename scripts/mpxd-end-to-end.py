"""mpxd を本物のスマホで動かし、プロキシと管理 API だけから動作を確かめる。標準ライブラリと curl だけを使う。

使い方: python -I scripts/mpxd-end-to-end.py <mpxd> <adb> <agent.jar> <端末のシリアル> <項目>...
項目:
  basic    出口がモバイル回線であること、プロキシのエラー応答
  rotate   IP を 8 回変える。変更中のエラー応答
  crash    切っている最中に mpxd を強制終了し、スマホが元に戻るか
  unplug   切っている最中に adb サーバーを止め(USB の切断の代わり)、スマホが戻り、回線も復帰するか
  limit    復帰の指示が届かないまま上限の時間が過ぎたら、agent が自分で回線を復帰させるか(agent を直接動かす)
  speed    10 MB を 3 回落とし、mpxd と agent のメモリを見る
  parallel 100 KB を 100 本同時に落とす
  churn    小さな要求を 100 本ずつ 12 回。agent のメモリと、開いているファイルの数が増え続けないか
  switch   同じスマホの 2 つ目の SIM の回線へ切り替えて戻す、を 3 往復。待機中の回線のエラー応答(SIM が 2 つ以上必要)

回線「test」は開始時のデータ用の SIM、「test2」はそれ以外の最初の SIM。有効でない eSIM なら、最初の切り替えで有効になる(終わっても有効のまま)。

回線が繰り返し切れる。シリアル、IP アドレス、認証情報は記録しない。結果は scripts/results へ。
"""

import datetime, json, pathlib, platform, secrets, subprocess, sys, tempfile, time, urllib.error, urllib.request

sys.stdout.reconfigure(encoding="utf-8")
mpxd, adb, agent, serial, *items = sys.argv[1:]
mpxd, agent = (str(pathlib.Path(p).resolve()) for p in (mpxd, agent))
here = pathlib.Path(__file__).resolve().parent
out = here / "results" / f"mpxd-end-to-end_{datetime.datetime.now():%Y%m%dT%H%M%S}.txt"
TOKEN, PASSWORD = secrets.token_hex(24), secrets.token_hex(24)
API, HTTP, SOCKS = "127.0.0.1:18081", "127.0.0.1:18080", "127.0.0.1:11080"
IP_URL = "https://icanhazip.com/"
failed = 0


def say(text):
    print(text, flush=True)
    with out.open("a", encoding="utf-8", newline="\n") as f:
        f.write(text + "\n")


def check(name, ok, note=""):
    global failed
    failed += not ok
    say(f"{'合格' if ok else '失敗'}  {name}{'  ' + str(note) if note != '' else ''}")


def api(method, path, body=None):
    request = urllib.request.Request(f"http://{API}{path}", body, {"Authorization": f"Bearer {TOKEN}"}, method=method)
    try:
        with urllib.request.urlopen(request, timeout=30) as r:
            return r.status, json.load(r)
    except urllib.error.HTTPError as e:
        return e.code, json.load(e)


class Events:
    """イベントを SSE で受け取る。決めた間隔で問い合わせ直すのではなく、届くまで待つ。"""

    def __init__(self, after=0):
        headers = {"Authorization": f"Bearer {TOKEN}", "Accept": "text/event-stream", "Last-Event-ID": str(after)}
        self.stream = urllib.request.urlopen(urllib.request.Request(f"http://{API}/events", None, headers), timeout=150)

    def until(self, want):
        seen = []
        for line in self.stream:
            if line.startswith(b"data: {\"id\""):
                seen.append(json.loads(line[6:]))
                if want(seen[-1]):
                    return seen
        raise SystemExit("イベントの流れが終わった")


def last_id():
    return api("GET", "/events")[1]["events"][-1]["id"]


def curl(*args, proxy=None, password=PASSWORD, line="test"):
    """(終了番号, HTTP のステータスコード, 拒否した理由, 中身)"""
    via = ["--proxy", proxy, "--proxy-user", f"me-line-{line}:{password}"] if proxy else []
    r = subprocess.run(["curl", "-sS", "-m", "40", "-D", "-", *via, *args], capture_output=True)
    head, body = [], r.stdout
    while body.startswith(b"HTTP/"):
        part, _, body = body.partition(b"\r\n\r\n")
        head.append(part.decode("latin-1"))
    first = head[0] if head else ""
    reason = next((l.split(": ")[1] for l in first.split("\r\n") if l.startswith("X-Mproxy-Error")), None)
    return r.returncode, int(first.split()[1]) if first else None, reason, body.decode("latin-1").strip()


def device(command):
    r = subprocess.run([adb, "-s", serial, "shell", command], capture_output=True, stdin=subprocess.DEVNULL, timeout=60)
    return r.stdout.decode(errors="replace").strip()


def check_settled(name):
    """agent が残っておらず、機内モードが切れ、データが入っているか。変わるのを最長 20 秒待つ。"""
    t, state = time.monotonic(), []
    while time.monotonic() - t < 20:
        state = device("pgrep -f '[m]proxy.MainKt' | wc -l; cmd connectivity airplane-mode; settings get global mobile_data").split()
        if state == ["0", "disabled", "1"]:
            return check(name, True, f"{time.monotonic() - t:.1f} 秒")
    check(name, False, f"agent の数・機内モード・データ = {state}")


def start():
    with open(work / "mpxd.log", "ab") as log:
        process = subprocess.Popen([mpxd, str(work / "config.toml")], stdout=log, stderr=log, stdin=subprocess.DEVNULL)
    t = time.monotonic()
    while True:  # 待ち受けが始まるまで
        try:
            events = Events()
            break
        except OSError:
            if process.poll() is not None or time.monotonic() - t > 20:
                raise SystemExit((work / "mpxd.log").read_text(encoding="utf-8"))
            time.sleep(0.05)
    events.until(lambda e: e.get("state") == "ready")
    return process, round(time.monotonic() - t, 1)


def rotation(events, line="test"):
    """始まりから終わりまで。(秒, 結果, 試した方法, IP が変わった)"""
    status, _ = api("POST", f"/lines/{line}/rotate")
    seen = events.until(lambda e: e["type"] == "rotation_finished")
    t0 = next(e["at_ms"] for e in seen if e["type"] == "rotation_started")
    tried = [f"{e['method']}/{e['hold_ms'] // 1000}s={e['result']}" for e in seen if e["type"] == "rotation_attempt"]
    return status, (seen[-1]["at_ms"] - t0) / 1000, seen[-1]["result"], tried


def basic(_):
    home = curl(IP_URL, "-4")[3]
    ips = api("GET", "/lines/test")[1]["ip"]
    check("IPv4 と IPv6 を確かめられている", ips.keys() == {"ipv4", "ipv6"})
    got = {name: curl(IP_URL, proxy=proxy) for name, proxy in
           [("HTTP の CONNECT", f"http://{HTTP}"), ("SOCKS5(名前はスマホ側で解決)", f"socks5h://{SOCKS}")]}
    got["通常の HTTP リクエスト"] = curl("http://icanhazip.com/", proxy=f"http://{HTTP}")
    for name, (code, _, _, ip) in got.items():
        check(f"{name}: 出口が管理 API が返す IP と同じで、自宅の IP ではない", code == 0 and ip in ips.values() and ip != home)
    for name, url, options, want in [
        ("パスワード違い", IP_URL, {"password": "x"}, (407, "authentication_required")),
        ("存在しない回線", IP_URL, {"line": "other"}, (502, "unknown_line")),
        ("スマホ自身への接続", "https://127.0.0.1/", {}, (403, "destination_denied")),
        ("スマホの内部ネットワークへの接続", "https://192.168.0.1/", {}, (403, "destination_denied")),
        ("存在しないホスト名", "https://nothing.invalid/", {}, (502, "dns_failed")),
    ]:
        _, status, reason, _ = curl(url, proxy=f"http://{HTTP}", **options)
        check(f"拒否する: {name}", (status, reason) == want, f"{status} {reason}")
    api("PUT", "/lines/test/enabled", b"false")
    check("拒否する: 無効にした回線", curl(IP_URL, proxy=f"http://{HTTP}")[1:3] == (502, "line_disabled"))
    api("PUT", "/lines/test/enabled", b"true")


def rotate(_):
    events, seen_ips, times = Events(last_id()), [api("GET", "/lines/test")[1]["ip"]], []
    for i in range(8):
        status, seconds, result, tried = rotation(events)
        events.until(lambda e: e.get("state") == "ready")
        seen_ips.append(api("GET", "/lines/test")[1]["ip"])
        through = curl(IP_URL, proxy=f"http://{HTTP}")[3] in seen_ips[-1].values()
        changed = all(seen_ips[-1][k] != seen_ips[-2][k] for k in ("ipv4", "ipv6"))
        check(f"{i + 1} 回目", (status, result) == (202, "changed") and changed and through, f"{seconds} 秒  {' '.join(tried)}")
        times.append(seconds)
    say(f"      2 回目以降: 最短 {min(times[1:])} 秒、最長 {max(times[1:])} 秒。IPv4 は {len({i['ipv4'] for i in seen_ips})} 種類 / {len(seen_ips)}")
    first = api("POST", "/lines/test/rotate")[1]
    again = api("POST", "/lines/test/rotate")
    check("変更中の 2 つ目の指示は、同じ操作に合流する", again == (202, {"operation": first["operation"], "joined": True}))
    refused = curl(IP_URL, proxy=f"http://{HTTP}")
    check("拒否する: 変更中", refused[1:3] == (502, "line_not_ready"), f"{refused[1]} {refused[2]}")
    events.until(lambda e: e["type"] == "rotation_finished")


def cut_then(action):
    """切ったことを確かめてから `action` を行う。"""
    events = Events(last_id())
    api("POST", "/lines/test/rotate")
    events.until(lambda e: e.get("state") in ("cutting", "restoring"))
    t = time.monotonic()
    while device("cmd connectivity airplane-mode") != "enabled":
        if time.monotonic() - t > 20:
            check("切れている最中を捕まえた", False)
            return False
    action()
    return True


def crash(process):
    if cut_then(process.kill):
        process.wait()
        check_settled("切っている最中の強制終了: スマホが元に戻る")
        restarted, seconds = start()
        check("起動し直すと、また使える", curl(IP_URL, proxy=f"http://{HTTP}")[0] == 0, f"{seconds} 秒で ready")
        return restarted


def unplug(_):
    after = last_id()
    if cut_then(lambda: subprocess.run([adb, "kill-server"], stdin=subprocess.DEVNULL, capture_output=True)):
        t = time.monotonic()
        events = Events(after)
        seen = events.until(lambda e: e["type"] == "rotation_finished")
        check("接続が切れた操作は、失敗と報告する", (seen[-1]["result"], seen[-1].get("reason")) == ("failed", "phone_lost"))
        events.until(lambda e: e.get("state") == "ready")
        check("adb が戻ると、また使える", curl(IP_URL, proxy=f"http://{HTTP}")[0] == 0, f"{time.monotonic() - t:.1f} 秒")
        check("機内モードは切れている", device("cmd connectivity airplane-mode") == "disabled")


def limit(_):
    command = "CLASSPATH=/data/local/tmp/mproxy-agent.jar exec app_process / mproxy.MainKt mproxy-limit-test"
    agent = subprocess.Popen([adb, "-s", serial, "shell", "-T", command], stdin=subprocess.PIPE, stdout=subprocess.PIPE)

    def wait(kind):
        for line in agent.stdout:
            if line.startswith(b'{"t":"%s"' % kind.encode()):
                return time.monotonic()

    wait("net_up")
    events = Events(last_id())
    agent.stdin.write(b'{"c":"cut","method":"airplane","limit_ms":5000}\n')
    agent.stdin.flush()
    sent, off, on = time.monotonic(), wait("radio_off"), wait("radio_on")
    check("上限 5 秒で復帰の指示が届かないと、自分で復帰させる", on is not None and 5 <= on - sent < 8, f"{off - sent:.1f} 秒後に切れ、{on - sent:.1f} 秒後に戻った")
    agent.stdin.close()
    agent.wait()
    events.until(lambda e: e.get("state") == "ready")  # mpxd の回線も一緒に切れている


def speed(process):
    for _ in range(3):
        r = subprocess.run(["curl", "-sS", "-m", "60", "-o", "-", "-w", "%{stderr}%{speed_download} %{size_download}", "--proxy", f"http://{HTTP}",
                            "--proxy-user", f"me-line-test:{PASSWORD}", "https://speed.cloudflare.com/__down?bytes=10000000"], capture_output=True)
        rate, size = r.stderr.split()[-2:]
        check("10 MB を欠けずに受け取る", r.returncode == 0 and len(r.stdout) == int(size) == 10_000_000, f"{float(rate) * 8 / 1e6:.1f} Mbps")
    say("      agent のメモリ: " + device("grep -E 'VmRSS|RssAnon' /proc/$(pgrep -f '[m]proxy.MainKt' | head -1)/status | tr -s '\\n\\t ' ' '"))
    if sys.platform == "win32":
        command = f"(Get-Process -Id {process.pid}).WorkingSet64"
        size = subprocess.run(["powershell", "-NoProfile", "-Command", command], capture_output=True).stdout
        say(f"      mpxd のメモリ: {int(size) // 1024} kB")


def parallel(_):
    urls = [a for _ in range(100) for a in ("-o", "-", "https://speed.cloudflare.com/__down?bytes=100000")]
    t = time.monotonic()
    r = subprocess.run(["curl", "-sS", "-m", "60", "--no-progress-meter", "-Z", "--parallel-immediate", "--parallel-max", "100", "--http1.1", "-w", "%{stderr}%{http_code} %{size_download}\n",
                        "--proxy", f"http://{HTTP}", "--proxy-user", f"me-line-test:{PASSWORD}", *urls], capture_output=True)
    lines = r.stderr.decode().splitlines()
    good = lines.count("200 100000")
    check("100 本とも欠けずに受け取る", good == 100, f"{good} 本、{time.monotonic() - t:.1f} 秒 {sorted({l for l in lines if l != '200 100000'})[:3] or ''}")
    t = time.monotonic()
    while (left := api("GET", "/lines/test")[1]["connections"]) and time.monotonic() - t < 10:
        pass
    check("終わった接続が残らない", left == 0, f"{time.monotonic() - t:.1f} 秒後に {left} 本")
    say("      agent のメモリ: " + device("grep -E 'VmRSS|RssAnon' /proc/$(pgrep -f '[m]proxy.MainKt' | head -1)/status | tr -s '\\n\\t ' ' '"))


def churn(_):
    urls = [a for _ in range(100) for a in ("-o", "-", "http://cp.cloudflare.com/generate_204")]
    good, memory, files = 0, [], []
    for _ in range(12):
        r = subprocess.run(["curl", "-sS", "-m", "20", "--no-progress-meter", "-Z", "--parallel-immediate", "--parallel-max", "100", "-w", "%{stderr}%{http_code}\\n",
                            "--proxy", f"http://{HTTP}", "--proxy-user", f"me-line-test:{PASSWORD}", *urls], capture_output=True)
        good += r.stderr.decode().splitlines().count("204")
        kb, n = device("p=$(pgrep -f '[m]proxy.MainKt' | head -1); grep RssAnon /proc/$p/status | tr -dc 0-9; echo; ls /proc/$p/fd | wc -l").split()
        memory.append(round(int(kb) / 1024))
        files.append(int(n))
    check("1200 本とも成功", good == 1200, good)
    check("開いているファイルの数が増えない", files[-1] <= files[0], files)
    say(f"      agent の RssAnon(MB): {memory}")


def switch(_):
    if len(sims) < 2:
        return check("SIM が 2 つ以上ある", False, sims)
    refused = curl(IP_URL, proxy=f"http://{HTTP}", line="test2")
    check("拒否する: 待機中の回線", refused[1:3] == (502, "line_standby"), f"{refused[1]} {refused[2]}")
    check("今使っている回線への切り替えは、何もしない", api("POST", "/lines/test/activate") == (200, {"active": True}))
    home, times, seen_ips = {curl(IP_URL, f"-{v}")[3] for v in "46"}, [], {}
    for i, target in enumerate(["test2", "test"] * 3):
        events = Events(last_id())
        status, _ = api("POST", f"/lines/{target}/activate")
        seen = events.until(lambda e: e["type"] == "activation_finished")
        times.append((seen[-1]["at_ms"] - next(e["at_ms"] for e in seen if e["type"] == "activation_started")) / 1000)
        views = {v["id"]: v for v in api("GET", "/lines")[1]["lines"]}
        other = "test" if target == "test2" else "test2"
        code, _, _, ip = curl(IP_URL, proxy=f"http://{HTTP}", line=target)
        ok = (status, seen[-1]["result"], views[target]["state"], views[other]["state"]) == (202, "activated", "ready", "standby")
        check(f"{i + 1} 回目: {target} へ", ok and code == 0 and ip in views[target]["ip"].values() and ip not in home, f"{times[-1]} 秒")
        seen_ips.setdefault(target, []).append(views[target]["ip"])
        if i == 0:
            status, seconds, result, tried = rotation(Events(last_id()), "test2")
            check("切り替えた先の回線でも IP を変えられる", (status, result) == (202, "changed"), f"{seconds} 秒  {result}  {' '.join(tried)}")
            Events(last_id() - 1).until(lambda e: e.get("line") == "test2" and e.get("state") == "ready")
    say(f"      切り替えの時間(秒): {times}")
    for line, ips in seen_ips.items():
        say(f"      {line}: IPv4 は {len({i.get('ipv4') for i in ips})} 種類、IPv6 は {len({i.get('ipv6') for i in ips})} 種類 / {len(ips)} 回")


with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as directory:
    work = pathlib.Path(directory)
    example = (here.parent / "server" / "config.example.toml").read_text(encoding="utf-8")
    for old, new in [
        ('program = "adb"', f"program = {json.dumps(adb)}"),
        ('"../agent/out/agent.jar"', json.dumps(agent)),
        ('"127.0.0.1:8081"', f'"{API}"'), ('"127.0.0.1:8080"', f'"{HTTP}"'), ('"127.0.0.1:1080"', f'"{SOCKS}"'),
        ('"XXXXXXXXXXXXXX"', json.dumps(serial)), ('id = "povo"', 'id = "test"'),
    ]:
        assert example.count(old) == 1, old
        example = example.replace(old, new)
    subprocess.run([adb, "-s", serial, "push", agent, "/data/local/tmp/mproxy-agent.jar"], capture_output=True, stdin=subprocess.DEVNULL, check=True)
    listed = device("CLASSPATH=/data/local/tmp/mproxy-agent.jar app_process / mproxy.MainKt --sims")
    listed = json.loads(next(l for l in listed.splitlines() if l.startswith("{")))
    sims = sorted(listed["sims"], key=lambda sim: sim["id"] != listed["data_sim"])  # データ用の SIM を先頭に
    assert example.count("sim = 1 ") == 1
    example = example.replace("sim = 1 ", f"sim = {sims[0]['id']} ")
    if len(sims) > 1:
        example += f'\n[[line]]\nid = "test2"\nphone = "pixel8a"\nsim = {sims[1]["id"]}\nfamilies = ["ipv4", "ipv6"]\nmax_connections = 256\n'
    (work / "config.toml").write_text(example, encoding="utf-8")
    (work / "credentials.toml").write_text(f'api_token = "{TOKEN}"\n[users]\nme = "{PASSWORD}"\n', encoding="utf-8")

    say(datetime.datetime.now().astimezone().isoformat(timespec="seconds"))
    say(device('echo "$(getprop ro.product.model) / Android $(getprop ro.build.version.release) / $(getprop ro.build.id) / '
               'SIM=$(getprop gsm.sim.operator.alpha) / $(getprop gsm.network.type) / wifi_on=$(settings get global wifi_on)"'))
    say("SIM: " + "、".join(f"{'test' if i == 0 else 'test2' if i == 1 else '-'}={sim['name']}({'有効' if sim['active'] else '無効'})" for i, sim in enumerate(sims)))
    say(f"サーバー: {platform.system()} {platform.release()}")
    process, seconds = start()
    try:
        check("起動", True, f"{seconds} 秒で ready")
        for item in items:
            say(f"--- {item}")
            process = {"basic": basic, "rotate": rotate, "crash": crash, "unplug": unplug, "limit": limit, "speed": speed, "parallel": parallel, "churn": churn, "switch": switch}[item](process) or process
        say("--- 終了")
        process.kill()
        process.wait()
        check_settled("終了後: agent が残らず、スマホは元の設定")
    finally:
        process.kill()
        process.wait()
        hide = [serial, TOKEN, PASSWORD]
        text = (work / "mpxd.log").read_text(encoding="utf-8")
        for secret in hide:
            text = text.replace(secret, "<伏せた>")
        print("mpxd の記録:\n" + text, file=sys.stderr)
say(f"失敗 {failed} 件")
sys.exit(failed > 0)
