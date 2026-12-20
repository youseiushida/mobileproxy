import android.content.Context;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.telephony.ServiceState;
import android.telephony.TelephonyCallback;
import android.telephony.TelephonyManager;
import java.lang.reflect.Field;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.util.Arrays;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * 機内モード(airplane)かモバイルデータ(data)で切っておく時間を変え、IP が変わるかを計測する。requestNetwork は最初から最後まで保持する。
 * idle は対照。回線を切らず、通信もしないで同じ時間だけ待つ。
 * 引数: <airplane|data|idle> <イベントを待つ上限の秒数> <切っておく秒数>...
 * 切っておく時間は、ネットワークの喪失(airplane では無線の停止も)の通知を受け取った時点から数える。
 * IPv4 はアドレス、IPv6 は先頭 64 ビットで比較する。アドレスは出力せず、同じものに同じ番号を付ける。
 */
public final class RotationHoldProbe {
    static final class Event {
        final String type; final Network net; final long at = SystemClock.elapsedRealtime();
        Event(String type, Network net) { this.type = type; this.net = net; }
    }
    static final LinkedBlockingQueue<Event> NET = new LinkedBlockingQueue<>();
    static final LinkedBlockingQueue<Event> RADIO = new LinkedBlockingQueue<>();
    static long limit;
    static boolean airplane, idle;

    static final class ShellContext extends android.content.ContextWrapper {
        ShellContext(Context base) { super(base); }
        @Override public String getPackageName() { return "com.android.shell"; }
        @Override public String getOpPackageName() { return "com.android.shell"; }
        @Override public Context getApplicationContext() { return this; }
        @Override public Object getSystemService(String name) {
            Object s = super.getSystemService(name);
            try {
                Field f = s.getClass().getDeclaredField("mContext");
                f.setAccessible(true);
                f.set(s, this);
            } catch (ReflectiveOperationException ignored) { }
            return s;
        }
    }

    static final class Radio extends TelephonyCallback implements TelephonyCallback.ServiceStateListener {
        int last = -1;
        @Override public void onServiceStateChanged(ServiceState s) {
            if (s.getState() == last) return;
            last = s.getState();
            NetHoldProbe.log("radio state=" + last);
            RADIO.add(new Event(last == ServiceState.STATE_POWER_OFF ? "off" : "on", null));
        }
    }

    static final class Net extends ConnectivityManager.NetworkCallback {
        volatile InetAddress v4, v6;
        boolean validated;
        @Override public void onAvailable(Network n) { validated = false; NET.add(new Event("up", n)); }
        @Override public void onLost(Network n) { NET.add(new Event("lost", n)); }
        @Override public void onCapabilitiesChanged(Network n, NetworkCapabilities c) {
            boolean v = c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED);
            if (v && !validated) NET.add(new Event("validated", n));
            validated = v;
        }
        @Override public void onLinkPropertiesChanged(Network n, LinkProperties p) {
            InetAddress a4 = null, a6 = null;
            for (LinkAddress a : p.getLinkAddresses()) {
                if (a.getAddress() instanceof Inet4Address) a4 = a.getAddress();
                else if (!a.getAddress().isLinkLocalAddress()) a6 = a.getAddress();
            }
            v4 = a4; v6 = a6;
            NET.add(new Event("links", n));
        }
    }

    static Event await(LinkedBlockingQueue<Event> q, String type) throws Exception {
        long end = SystemClock.elapsedRealtime() + limit * 1000;
        for (Event e; (e = q.poll(end - SystemClock.elapsedRealtime(), TimeUnit.MILLISECONDS)) != null; )
            if (e.type.equals(type)) return e;
        throw new java.util.concurrent.TimeoutException("event not received: " + type);
    }

    static void cut(boolean off) throws Exception {
        if (idle) return;
        String[] cmd = airplane ? new String[] {"cmd", "connectivity", "airplane-mode", off ? "enable" : "disable"}
                : new String[] {"cmd", "phone", "data", off ? "disable" : "enable"};
        int rc = new ProcessBuilder(cmd).inheritIO().start().waitFor();
        if (rc != 0) throw new IllegalStateException(String.join(" ", cmd) + " rc=" + rc);
    }

    static String id(InetAddress a) throws Exception {
        if (a == null) return "none";
        if (a instanceof Inet4Address) return NetHoldProbe.label(a);
        byte[] b = a.getAddress();
        Arrays.fill(b, 8, 16, (byte) 0);
        return NetHoldProbe.label(InetAddress.getByAddress(b));
    }

    static String fetch(Network n, boolean v4) throws Exception {
        try { return id(NetHoldProbe.fetch(n, v4)[0]); }
        catch (java.io.IOException first) {
            // ネットワークが使えると確かめられる前は失敗しうるので、確認の通知を待って 1 回だけ再試行する
            await(NET, "validated");
            try { return id(NetHoldProbe.fetch(n, v4)[0]); } catch (java.io.IOException e) { return "unknown"; }
        }
    }

    /** {端末側 v4, 外 v4, 端末側 v6, 外 v6} */
    static String[] observe(Net cb, Network n) throws Exception {
        String p4 = fetch(n, true), p6 = fetch(n, false);
        return new String[] {id(cb.v4), p4, id(cb.v6), p6};
    }

    static String diff(String a, String b) {
        return a.equals("unknown") || b.equals("unknown") || a.equals("none") || b.equals("none")
                ? "unknown" : a.equals(b) ? "same" : "changed";
    }

    public static void main(String[] args) {
        int rc = 1;
        airplane = args[0].equals("airplane");
        idle = args[0].equals("idle");
        if (!airplane && !idle && !args[0].equals("data")) throw new IllegalArgumentException(args[0]);
        limit = Long.parseLong(args[1]);
        try {
            Looper.prepareMainLooper();
            // 通常のアプリでは起動時に済んでいる、電話機能の初期化
            Class<?> tsm = Class.forName("android.os.TelephonyServiceManager");
            Class.forName("android.telephony.TelephonyFrameworkInitializer")
                    .getMethod("setTelephonyServiceManager", tsm).invoke(null, tsm.getConstructor().newInstance());
            ConnectivityManager cm = NetHoldProbe.connectivity();
            Field f = ConnectivityManager.class.getDeclaredField("mContext");
            f.setAccessible(true);
            Context shell = new ShellContext(((android.content.ContextWrapper) f.get(cm)).getBaseContext());
            HandlerThread ht = new HandlerThread("callbacks");
            ht.start();
            Handler h = new Handler(ht.getLooper());
            ((TelephonyManager) shell.getSystemService(Context.TELEPHONY_SERVICE))
                    .registerTelephonyCallback(h::post, new Radio());
            await(RADIO, "on");
            Net cb = new Net();
            cm.requestNetwork(new NetworkRequest.Builder()
                    .addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build(), cb, h);
            Network net = await(NET, "up").net;
            String[] before = observe(cb, net);
            NetHoldProbe.log("start " + String.join(" ", before));
            for (int i = 2; i < args.length; i++) {
                long hold = Math.round(Double.parseDouble(args[i]) * 1000);
                NET.clear(); RADIO.clear();
                long t0 = SystemClock.elapsedRealtime();
                cut(true);
                long lost = idle ? t0 : await(NET, "lost").at, off = airplane ? await(RADIO, "off").at : lost, down = Math.max(lost, off);
                long rest = down + hold - SystemClock.elapsedRealtime();
                if (rest > 0) Thread.sleep(rest);
                long t1 = SystemClock.elapsedRealtime();
                cut(false);
                Event up = idle ? new Event("up", net) : await(NET, "up");
                net = up.net;
                String[] after = observe(cb, up.net);
                long done = SystemClock.elapsedRealtime();
                NetHoldProbe.log("TRIAL " + args[0] + " hold=" + args[i] + "s lost=" + (lost - t0) + "ms radio_off=" + (airplane ? (off - t0) + "ms" : "-")
                        + " actual_off=" + (t1 - down) + "ms up=" + (up.at - t1) + "ms observed=" + (done - t1)
                        + "ms | v4_local=" + diff(before[0], after[0]) + " v4_public=" + diff(before[1], after[1])
                        + " v6_local=" + diff(before[2], after[2]) + " v6_public=" + diff(before[3], after[3])
                        + " | " + String.join(" ", after));
                before = after;
            }
            rc = 0;
        } catch (Throwable e) {
            NetHoldProbe.log("ERROR " + e);
            e.printStackTrace(System.out);
        } finally {
            try { cut(false); } catch (Exception e) { NetHoldProbe.log("RESTORE FAILED " + e); }
        }
        System.out.flush();
        System.exit(rc);
    }
}
