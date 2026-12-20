import android.content.AttributionSource;
import android.content.Context;
import android.content.ContextWrapper;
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
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.lang.reflect.Constructor;
import java.lang.reflect.Field;
import java.net.Inet4Address;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;
import javax.net.ssl.SSLParameters;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.SSLSocketFactory;

/**
 * shell 権限(APK なし)で requestNetwork を保持できるか、bindSocket でモバイル回線から出られるかを計測する。
 * 引数: <mobile_data_always_on の元の値> <保持する秒数> <ネットワークの変化を待つ上限の秒数>
 * IP アドレスは出力せず、同じものに同じ番号(ip#N)を付ける。
 */
public final class NetHoldProbe {
    static final long T0 = SystemClock.elapsedRealtime();
    static final Map<String, Integer> IPS = new LinkedHashMap<>();

    static synchronized void log(String s) {
        System.out.println(String.format("%7d ms  %s", SystemClock.elapsedRealtime() - T0, s));
    }

    static synchronized String label(InetAddress a) {
        Integer n = IPS.get(a.getHostAddress());
        if (n == null) IPS.put(a.getHostAddress(), n = IPS.size() + 1);
        byte[] b = a.getAddress();
        boolean cgnat = b.length == 4 && (b[0] & 255) == 100 && (b[1] & 0xC0) == 64;
        String scope = a.isLinkLocalAddress() ? "link-local" : cgnat ? "cgnat"
                : a.isSiteLocalAddress() ? "private" : "global";
        return "ip#" + n + "(v" + (b.length == 4 ? 4 : 6) + "," + scope + ")";
    }

    static final class ShellContext extends ContextWrapper {
        ShellContext(Context base) { super(base); }
        @Override public String getPackageName() { return "com.android.shell"; }
        @Override public String getOpPackageName() { return "com.android.shell"; }
        @Override public AttributionSource getAttributionSource() {
            return new AttributionSource.Builder(2000).setPackageName("com.android.shell").build();
        }
    }

    static ConnectivityManager connectivity() throws Exception {
        Class<?> at = Class.forName("android.app.ActivityThread");
        Constructor<?> c = at.getDeclaredConstructor();
        c.setAccessible(true);
        Object thread = c.newInstance();
        Field cur = at.getDeclaredField("sCurrentActivityThread");
        cur.setAccessible(true);
        cur.set(null, thread);
        Field sys = at.getDeclaredField("mSystemThread");
        sys.setAccessible(true);
        sys.setBoolean(thread, true);
        Context base = (Context) at.getDeclaredMethod("getSystemContext").invoke(thread);
        ConnectivityManager cm = (ConnectivityManager) base.getSystemService(Context.CONNECTIVITY_SERVICE);
        Field ctx = ConnectivityManager.class.getDeclaredField("mContext");
        ctx.setAccessible(true);
        ctx.set(cm, new ShellContext(base));
        return cm;
    }

    static final class Watch extends ConnectivityManager.NetworkCallback {
        final String name;
        final LinkedBlockingQueue<Network> up = new LinkedBlockingQueue<>();
        final LinkedBlockingQueue<Network> down = new LinkedBlockingQueue<>();
        String caps = "", links = "";
        Watch(String name) { this.name = name; }
        @Override public void onAvailable(Network n) { log(name + " onAvailable net=" + n); up.add(n); }
        @Override public void onLosing(Network n, int ms) { log(name + " onLosing net=" + n + " in=" + ms); }
        @Override public void onLost(Network n) { log(name + " onLost net=" + n); down.add(n); }
        @Override public void onUnavailable() { log(name + " onUnavailable"); }
        @Override public void onCapabilitiesChanged(Network n, NetworkCapabilities c) {
            String s = "validated=" + c.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)
                    + " foreground=" + c.hasCapability(NetworkCapabilities.NET_CAPABILITY_FOREGROUND);
            if (!s.equals(caps)) log(name + " onCapabilitiesChanged net=" + n + " " + s);
            caps = s;
        }
        @Override public void onLinkPropertiesChanged(Network n, LinkProperties p) {
            StringBuilder b = new StringBuilder();
            for (LinkAddress a : p.getLinkAddresses()) b.append(' ').append(label(a.getAddress()));
            if (!b.toString().equals(links)) log(name + " onLinkPropertiesChanged net=" + n + b);
            links = b.toString();
        }
    }

    static void settings(String value) throws Exception {
        int rc = new ProcessBuilder("settings", "put", "global", "mobile_data_always_on", value)
                .inheritIO().start().waitFor();
        log("mobile_data_always_on=" + value + " rc=" + rc);
    }

    /** net が null なら端末の既定の経路。それ以外は固定し、失敗してもフォールバックしない。 */
    static void egress(String name, Network net, boolean v4) {
        long t = SystemClock.elapsedRealtime();
        String head = "egress " + name + " v" + (v4 ? 4 : 6);
        try {
            InetAddress[] a = fetch(net, v4);
            log(head + " OK public=" + label(a[0]) + " local=" + label(a[1])
                    + " took=" + (SystemClock.elapsedRealtime() - t) + "ms");
        } catch (Exception e) {
            log(head + " FAILED " + e.getClass().getSimpleName()
                    + " took=" + (SystemClock.elapsedRealtime() - t) + "ms");
        }
    }

    /** {外から見た IP, 端末側の IP} を返す。 */
    static InetAddress[] fetch(Network net, boolean v4) throws Exception {
        String host = v4 ? "ipv4.icanhazip.com" : "ipv6.icanhazip.com";
        try (Socket raw = new Socket()) {
            if (net != null) net.bindSocket(raw);
            InetAddress dst = null;
            for (InetAddress a : net == null ? InetAddress.getAllByName(host) : net.getAllByName(host))
                if ((a instanceof Inet4Address) == v4) { dst = a; break; }
            if (dst == null) throw new java.io.IOException("no address");
            raw.setSoTimeout(8000);
            raw.connect(new InetSocketAddress(dst, 443), 8000);
            InetAddress local = raw.getLocalAddress();
            SSLSocket tls = (SSLSocket) ((SSLSocketFactory) SSLSocketFactory.getDefault())
                    .createSocket(raw, host, 443, true);
            SSLParameters p = tls.getSSLParameters();
            p.setEndpointIdentificationAlgorithm("HTTPS");
            tls.setSSLParameters(p);
            tls.getOutputStream().write(("GET / HTTP/1.1\r\nHost: " + host
                    + "\r\nConnection: close\r\n\r\n").getBytes("US-ASCII"));
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            InputStream in = tls.getInputStream();
            byte[] buf = new byte[4096];
            for (int n; out.size() < 65536 && (n = in.read(buf)) > 0; ) out.write(buf, 0, n);
            String r = out.toString("US-ASCII");
            String body = r.substring(r.indexOf("\r\n\r\n") + 4).trim();
            if (!body.matches("[0-9a-fA-F:.]+")) throw new java.io.IOException("unexpected body: "
                    + r.substring(0, Math.min(r.length(), 40)).replace("\r\n", " "));
            return new InetAddress[] {InetAddress.getByName(body), local};
        }
    }

    static void both(String name, Network net) { egress(name, net, true); egress(name, net, false); }

    public static void main(String[] args) {
        int rc = 1;
        String original = args[0];
        long hold = Long.parseLong(args[1]), limit = Long.parseLong(args[2]);
        try {
            Looper.prepareMainLooper();
            log("uid=" + android.os.Process.myUid());
            ConnectivityManager cm = connectivity();
            HandlerThread ht = new HandlerThread("callbacks");
            ht.start();
            Handler h = new Handler(ht.getLooper());
            NetworkRequest cellular = new NetworkRequest.Builder()
                    .addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build();

            log("== A: 見るだけ。要求なし");
            Watch watch = new Watch("watch");
            cm.registerNetworkCallback(cellular, watch, h);
            log("A up=" + (watch.up.poll(5, TimeUnit.SECONDS) != null));
            settings("0");
            boolean lostBefore = watch.down.poll(limit, TimeUnit.SECONDS) != null;
            log("RESULT A 要求が無いとネットワークが消える=" + lostBefore);

            log("== B: requestNetwork を保持");
            Watch req = new Watch("request");
            long t = SystemClock.elapsedRealtime();
            cm.requestNetwork(cellular, req, h);
            Network net = req.up.poll(limit, TimeUnit.SECONDS);
            log("RESULT B ネットワークを得た=" + (net != null) + " took=" + (SystemClock.elapsedRealtime() - t) + "ms");
            if (net != null) {
                both("bound", net);
                both("default", null);
                boolean lost = req.down.poll(hold, TimeUnit.SECONDS) != null;
                log("RESULT B " + hold + " 秒の無通信でも保持=" + !lost);
                both("bound", net);
            }

            log("== C: 要求をやめる");
            watch.down.clear();
            cm.unregisterNetworkCallback(req);
            boolean lostAfter = watch.down.poll(limit, TimeUnit.SECONDS) != null;
            log("RESULT C やめるとネットワークが消える=" + lostAfter);
            if (net != null) {
                both("bound-after-lost", net);
                both("default", null);
            }
            rc = 0;
        } catch (Throwable e) {
            log("ERROR " + e);
            e.printStackTrace(System.out);
        } finally {
            try { settings(original); } catch (Exception e) { log("RESTORE FAILED " + e); }
        }
        System.out.flush();
        System.exit(rc);
    }
}
