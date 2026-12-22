import android.content.Context;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.NetworkSpecifier;
import android.net.TelephonyNetworkSpecifier;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.telephony.SubscriptionInfo;
import android.telephony.SubscriptionManager;
import android.telephony.TelephonyManager;
import java.lang.reflect.Field;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * 1 台に SIM が 2 つあるとき、(1) データ用でない SIM でも同時に通信できるか、(2) データ用の SIM の切り替えに何秒かかるかを計測する。
 * 引数: run <往復の回数> <元のデータ用 SIM の subId> <mobile_dataN=値,...>  /  restore <元の subId> <mobile_dataN=値,...>
 * IP アドレスは出力せず、同じものに同じ番号(ip#N)を付ける。先頭部分(IPv4 は /16、IPv6 は /32)にも番号(pfx#N)を付ける。
 */
public final class DualSimProbe {
    static final int REQUEST_LIMIT_MS = 15000, FIRST_LIMIT_S = 20, SWITCH_LIMIT_S = 40;
    static final Map<String, Integer> PREFIXES = new LinkedHashMap<>();
    static ConnectivityManager cm;
    static SubscriptionManager subs;
    static TelephonyManager phone;
    static Handler handler;

    static void log(String s) { NetHoldProbe.log(s); }

    static final class Event {
        final String type; final Network net; final int sub;
        Event(String type, Network net, int sub) { this.type = type; this.net = net; this.sub = sub; }
    }

    static final class Watch extends ConnectivityManager.NetworkCallback {
        final String name;
        final LinkedBlockingQueue<Event> events = new LinkedBlockingQueue<>();
        final Map<Network, Integer> subOf = new ConcurrentHashMap<>();
        final Map<Network, Boolean> validated = new ConcurrentHashMap<>();
        Watch(String name) { this.name = name; }
        @Override public void onAvailable(Network n) { log(name + " onAvailable net=" + n); }
        @Override public void onLost(Network n) {
            log(name + " onLost net=" + n + " sub=" + subOf.get(n));
            events.add(new Event("lost", n, subOf.getOrDefault(n, -1)));
        }
        @Override public void onUnavailable() { log(name + " onUnavailable"); events.add(new Event("unavailable", null, -1)); }
        @Override public void onCapabilitiesChanged(Network n, NetworkCapabilities c) {
            NetworkSpecifier s = c.getNetworkSpecifier();
            int sub = s instanceof TelephonyNetworkSpecifier ? ((TelephonyNetworkSpecifier) s).getSubscriptionId() : -1;
            boolean ok = c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
            if (subOf.put(n, sub) == null) {
                log(name + " network net=" + n + " sub=" + sub);
                events.add(new Event("up", n, sub));
            }
            if (ok && !Boolean.TRUE.equals(validated.put(n, ok))) {
                log(name + " validated net=" + n + " sub=" + sub);
                events.add(new Event("validated", n, sub));
            }
        }
    }

    static String prefix(InetAddress a) {
        byte[] b = a.getAddress();
        StringBuilder k = new StringBuilder();
        for (int i = 0; i < (b.length == 4 ? 2 : 4); i++) k.append(b[i] & 255).append('.');
        synchronized (PREFIXES) {
            Integer n = PREFIXES.get(k.toString());
            if (n == null) PREFIXES.put(k.toString(), n = PREFIXES.size() + 1);
            return "pfx#" + n;
        }
    }

    static String egress(Network net, boolean v4) {
        for (int attempt = 0; ; attempt++) {
            try {
                InetAddress[] a = NetHoldProbe.fetch(net, v4);
                return NetHoldProbe.label(a[0]) + "/" + prefix(a[0]) + " local=" + NetHoldProbe.label(a[1]);
            } catch (Exception e) {
                if (attempt == 1) return "FAILED(" + e.getClass().getSimpleName() + ")";
            }
        }
    }

    static void both(String name, Network net) {
        log("egress " + name + " v4=" + egress(net, true));
        log("egress " + name + " v6=" + egress(net, false));
    }

    static NetworkRequest request(int sub) {
        NetworkRequest.Builder b = new NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET);
        if (sub >= 0) b.setNetworkSpecifier(new TelephonyNetworkSpecifier.Builder().setSubscriptionId(sub).build());
        return b.build();
    }

    static String sh(String command) throws Exception {
        Process p = new ProcessBuilder("sh", "-c", command).redirectErrorStream(true).start();
        String out = new String(p.getInputStream().readAllBytes(), "UTF-8").trim();
        p.waitFor();
        return out;
    }

    static String state(List<Integer> ids) throws Exception {
        StringBuilder b = new StringBuilder("default_data_sub=" + SubscriptionManager.getDefaultDataSubscriptionId());
        for (int id : ids) b.append(" mobile_data").append(id).append('=').append(sh("settings get global mobile_data" + id));
        return b.toString();
    }

    static void setDefault(int sub) throws Exception {
        SubscriptionManager.class.getMethod("setDefaultDataSubId", int.class).invoke(subs, sub);
    }

    static void setData(int sub, boolean on) {
        phone.createForSubscriptionId(sub).setDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER, on);
    }

    static void restore(int original, String flags) {
        try {
            setDefault(original);
            for (String f : flags.split(",")) {
                if (f.isEmpty()) continue;
                String[] kv = f.split("=");
                setData(Integer.parseInt(kv[0].substring("mobile_data".length())), kv[1].equals("1"));
            }
            log("restored default_data_sub=" + original + " " + flags);
        } catch (Throwable e) {
            log("RESTORE FAILED " + e);
        }
    }

    /** アプリなら起動時に済んでいる準備をして、各サービスを使えるようにする。 */
    static Context init() throws Exception {
        Looper.prepareMainLooper();
        cm = NetHoldProbe.connectivity();
        Field f = ConnectivityManager.class.getDeclaredField("mContext");
        f.setAccessible(true);
        Context context = (Context) f.get(cm);
        // app_process では電話機能のサービスの登録が未初期化なので、アプリの起動時と同じ初期化を行う
        Class<?> manager = Class.forName("android.os.TelephonyServiceManager");
        java.lang.reflect.Constructor<?> create = manager.getDeclaredConstructor();
        create.setAccessible(true);
        Class.forName("android.telephony.TelephonyFrameworkInitializer")
                .getMethod("setTelephonyServiceManager", manager).invoke(null, create.newInstance());
        subs = SubscriptionManager.class.getConstructor(Context.class).newInstance(context);
        phone = TelephonyManager.class.getConstructor(Context.class).newInstance(context);
        HandlerThread ht = new HandlerThread("callbacks");
        ht.start();
        handler = new Handler(ht.getLooper());
        return context;
    }

    /** SIM を指定しない要求で、指定した SIM の回線が確認されるまで待つ。得られなければ null。 */
    static Network await(Watch any, int sub, long deadline) throws InterruptedException {
        for (Map.Entry<Network, Boolean> e : any.validated.entrySet())
            if (e.getValue() && Integer.valueOf(sub).equals(any.subOf.get(e.getKey())) && cm.getNetworkCapabilities(e.getKey()) != null) return e.getKey();
        for (Event e; (e = any.events.poll(Math.max(1, deadline - SystemClock.elapsedRealtime()), TimeUnit.MILLISECONDS)) != null; )
            if (e.type.equals("validated") && e.sub == sub) return e.net;
        return null;
    }

    /** SIM を指定した要求を全部同時に出し、それぞれ通信できるかを見る。 */
    static void simultaneous(String title, List<Integer> ids) throws Exception {
        log("== 同時に使えるか: " + title + " / " + state(ids));
        List<Watch> watches = new ArrayList<>();
        long t0 = SystemClock.elapsedRealtime();
        for (int id : ids) {
            Watch w = new Watch("sub" + id);
            watches.add(w);
            cm.requestNetwork(request(id), w, handler, REQUEST_LIMIT_MS);
        }
        List<Network> got = new ArrayList<>();
        for (int i = 0; i < ids.size(); i++) {
            Watch w = watches.get(i);
            Network net = null;
            String result = "要求に応答なし";
            long deadline = t0 + REQUEST_LIMIT_MS + 3000;
            for (Event e; (e = w.events.poll(Math.max(1, deadline - SystemClock.elapsedRealtime()), TimeUnit.MILLISECONDS)) != null; ) {
                if (e.type.equals("unavailable")) { result = "得られない(onUnavailable)"; break; }
                if (e.type.equals("up")) { net = e.net; result = "得たが、確認(validated)されない"; }
                if (e.type.equals("validated")) { net = e.net; result = "得た"; break; }
                if (e.type.equals("lost")) { net = null; result = "得た後に失った"; break; }
            }
            log("RESULT 同時 " + title + " sub" + ids.get(i) + ": " + result + " (" + (SystemClock.elapsedRealtime() - t0) + "ms)");
            got.add(net);
        }
        for (int i = 0; i < ids.size(); i++) if (got.get(i) != null) both("sub" + ids.get(i), got.get(i));
        for (Watch w : watches) cm.unregisterNetworkCallback(w);
    }

    public static void main(String[] args) {
        int rc = 1, original = Integer.parseInt(args["run".equals(args[0]) ? 2 : 1]);
        String flags = args["run".equals(args[0]) ? 3 : 2];
        try {
            init();
            if (args[0].equals("restore")) { restore(original, flags); System.exit(0); }

            int rounds = Integer.parseInt(args[1]);
            List<Integer> ids = new ArrayList<>();
            Map<Integer, String> names = new LinkedHashMap<>();
            for (SubscriptionInfo s : subs.getActiveSubscriptionInfoList()) {
                ids.add(s.getSubscriptionId());
                names.put(s.getSubscriptionId(), String.valueOf(s.getDisplayName()));
                log("sub" + s.getSubscriptionId() + " slot=" + s.getSimSlotIndex() + " name=" + s.getDisplayName()
                        + " carrier_id=" + s.getCarrierId() + " embedded=" + s.isEmbedded());
            }
            if (ids.size() != 2 || !ids.contains(original)) throw new IllegalStateException("有効な SIM が 2 つではない: " + ids);
            int other = ids.get(0) == original ? ids.get(1) : ids.get(0);
            log("start " + state(ids));

            Watch any = new Watch("any");
            cm.requestNetwork(request(-1), any, handler);
            Network current = null;
            for (Event e; (e = any.events.poll(SWITCH_LIMIT_S, TimeUnit.SECONDS)) != null; )
                if (e.type.equals("validated")) { current = e.net; break; }
            if (current == null) throw new IllegalStateException("モバイル回線が無い");
            both("any(sub" + any.subOf.get(current) + ")", current);

            simultaneous("そのまま", ids);

            // 切り替えは 2 通りを交互に試す。data_on = 相手の SIM のデータをオンにするだけ、default = データ用の SIM を変えるだけ
            for (int i = 1; i <= rounds * 2; i++) {
                int from = SubscriptionManager.getDefaultDataSubscriptionId(), target = from == original ? other : original;
                String how = i % 2 == 1 ? "data_on" : "default";
                log("== 切り替え " + i + " (" + how + "): sub" + from + " から sub" + target + "(" + names.get(target) + ") へ / " + state(ids));
                any.events.clear();
                long t0 = SystemClock.elapsedRealtime(), lost = -1, up = -1, valid = -1;
                if (how.equals("data_on")) setData(target, true); else setDefault(target);
                Network net = null;
                boolean helped = false;
                long deadline = t0 + FIRST_LIMIT_S * 1000;
                while (valid < 0) {
                    Event e = any.events.poll(Math.max(1, deadline - SystemClock.elapsedRealtime()), TimeUnit.MILLISECONDS);
                    long t = SystemClock.elapsedRealtime() - t0;
                    if (e == null) {
                        if (helped || how.equals("data_on")) break;
                        log("default だけでは " + FIRST_LIMIT_S + " 秒待っても来ない。データもオンにする / " + state(ids));
                        setData(target, true);
                        helped = true;
                        deadline = SystemClock.elapsedRealtime() + SWITCH_LIMIT_S * 1000;
                    } else if (e.type.equals("lost") && e.sub != target) lost = t;
                    else if (e.type.equals("up") && e.sub == target) up = t;
                    else if (e.type.equals("validated") && e.sub == target) { valid = t; net = e.net; }
                }
                String v4 = net == null ? "-" : egress(net, true), v6 = net == null ? "-" : egress(net, false);
                log("SWITCH " + i + " " + how + (helped ? "+data_on" : "") + " to=" + names.get(target) + " lost=" + lost + "ms up=" + up
                        + "ms validated=" + valid + "ms egress_done=" + (SystemClock.elapsedRealtime() - t0) + "ms v4=" + v4 + " v6=" + v6 + " / " + state(ids));
                if (i == 1) simultaneous("データ用を入れ替えた後", ids);
            }
            cm.unregisterNetworkCallback(any);
            rc = 0;
        } catch (Throwable e) {
            log("ERROR " + e);
            e.printStackTrace(System.out);
        } finally {
            if (args[0].equals("run")) restore(original, flags);
        }
        System.out.flush();
        System.exit(rc);
    }
}
