import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.net.Network;
import android.os.SystemClock;
import android.telephony.SubscriptionInfo;
import android.telephony.SubscriptionManager;
import android.telephony.euicc.EuiccManager;
import java.util.List;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/**
 * 保存されているが有効でない eSIM へ、shell 権限で切り替えられるか、何秒かかるかを計測する。
 * 3 つ目の eSIM が無くても測れるように、データ用でない eSIM をいったん無効にして、その状態を作る。
 * 引数: run <元のデータ用 SIM の subId> <mobile_dataN=値,...> <元から有効な subId,...>  /  restore <同じ 3 つ>
 *       disable <subId> なら、その eSIM を無効にするだけ(mpxd の確認の準備に使う)。
 * IP アドレスは出力しない。終わったら、有効な eSIM、データ用の SIM、SIM ごとのデータの設定を元へ戻す。
 */
public final class EsimProbe {
    static final int PORTS = 2, LIMIT_S = 90;
    static EuiccManager euicc;
    static PendingIntent result;
    static final LinkedBlockingQueue<Boolean> changed = new LinkedBlockingQueue<>();

    static void log(String s) { NetHoldProbe.log(s); }

    /** PendingIntent は公開されていない getBasePackageName で呼び出し元を決める。shell の名前を返す。 */
    static final class Shell extends android.content.ContextWrapper {
        Shell(Context base) { super(base); }
        public String getBasePackageName() { return "com.android.shell"; }
    }

    @SuppressWarnings("unchecked")
    static List<SubscriptionInfo> stored() throws Exception {
        return (List<SubscriptionInfo>) SubscriptionManager.class.getMethod("getAvailableSubscriptionInfoList").invoke(DualSimProbe.subs);
    }

    static SubscriptionInfo info(int sub) throws Exception {
        for (SubscriptionInfo s : stored()) if (s.getSubscriptionId() == sub) return s;
        throw new IllegalStateException("sub" + sub + " が無い");
    }

    static boolean active(int sub) { return DualSimProbe.subs.isActiveSubscriptionId(sub); }

    static String state() throws Exception {
        StringBuilder b = new StringBuilder();
        for (SubscriptionInfo s : stored())
            b.append("sub").append(s.getSubscriptionId()).append('(').append(s.getDisplayName())
                    .append(s.isEmbedded() ? " eSIM" : " SIM").append(active(s.getSubscriptionId())
                            ? " 有効 slot=" + s.getSimSlotIndex() + " port=" + s.getPortIndex() : " 無効").append(") ");
        b.append("data_sub=").append(SubscriptionManager.getDefaultDataSubscriptionId()).append(" 空きポート=");
        for (int p = 0; p < PORTS; p++) if (euicc.isSimPortAvailable(p)) b.append(p).append(' ');
        return b.toString().trim();
    }

    static int freePort() {
        for (int p = 0; p < PORTS; p++) if (euicc.isSimPortAvailable(p)) return p;
        return -1;
    }

    /** sub を port で有効にする(-1 ならその port の eSIM を無効にする)。有効・無効が want になるまでの時間を返す。 */
    static long switchTo(int sub, int port, int watch, boolean want) throws Exception {
        long t0 = SystemClock.elapsedRealtime(), deadline = t0 + LIMIT_S * 1000;
        changed.clear();
        euicc.switchToSubscription(sub, port, result);
        while (active(watch) != want) {
            if (changed.poll(Math.max(1, deadline - SystemClock.elapsedRealtime()), TimeUnit.MILLISECONDS) == null && active(watch) != want)
                throw new IllegalStateException(LIMIT_S + " 秒待っても sub" + watch + " が" + (want ? "有効" : "無効") + "にならない");
        }
        return SystemClock.elapsedRealtime() - t0;
    }

    /** sub をデータ用にして、その回線でグローバル IP を確認できるまでの時間を返す。 */
    static String online(DualSimProbe.Watch any, int sub, long t0) throws Exception {
        long t1 = SystemClock.elapsedRealtime();
        // データをオンにするだけでは、すでにオンの SIM はデータ用にならない(T091119 の RESULT 5)。両方行う
        DualSimProbe.setData(sub, true);
        DualSimProbe.setDefault(sub);
        Network net = DualSimProbe.await(any, sub, t1 + LIMIT_S * 1000);
        if (net == null) return "回線を得られない";
        long valid = SystemClock.elapsedRealtime();
        String v4 = DualSimProbe.egress(net, true), v6 = DualSimProbe.egress(net, false);
        return "データ用にしてから確認まで=" + (valid - t1) + "ms 全体=" + (SystemClock.elapsedRealtime() - t0) + "ms v4=" + v4 + " v6=" + v6;
    }

    static void restore(int original, String flags, String wanted) {
        try {
            for (String id : wanted.split(",")) {
                int sub = Integer.parseInt(id);
                if (!active(sub)) log("restore: sub" + sub + " を有効にする " + switchTo(sub, freePort(), sub, true) + "ms");
            }
        } catch (Throwable e) {
            log("RESTORE FAILED " + e);
        }
        DualSimProbe.restore(original, flags);
    }

    public static void main(String[] args) {
        int rc = 1, original = Integer.parseInt(args[1]);
        try {
            Context context = DualSimProbe.init();
            euicc = EuiccManager.class.getConstructor(Context.class).newInstance(context);
            // 結果の通知は受け取れない(app_process は受信を登録できない)。SIM の一覧の変化で完了を知る
            result = PendingIntent.getBroadcast(new Shell(context), 0, new Intent("mproxy.esim.result").setPackage("com.android.shell"), PendingIntent.FLAG_IMMUTABLE);
            // 通知の登録は、サービスが持つ Context の名前で呼び出し元を確かめる。shell の Context に差し替える
            Object registry = context.getSystemService("telephony_registry");
            java.lang.reflect.Field owner = registry.getClass().getDeclaredField("mContext");
            owner.setAccessible(true);
            owner.set(registry, context);
            DualSimProbe.subs.addOnSubscriptionsChangedListener(DualSimProbe.handler::post, new SubscriptionManager.OnSubscriptionsChangedListener() {
                @Override public void onSubscriptionsChanged() { changed.add(true); }
            });
            if (args[0].equals("restore")) { restore(original, args[2], args[3]); System.exit(0); }
            if (args[0].equals("disable")) {
                log("sub" + original + " が無効になるまで=" + switchTo(-1, info(original).getPortIndex(), original, false) + "ms / " + state());
                System.exit(0);
            }

            log("start " + state());
            String[] ids = args[3].split(",");
            if (ids.length != 2) throw new IllegalStateException("有効な SIM が 2 つではない");
            int other = Integer.parseInt(ids[0]) == original ? Integer.parseInt(ids[1]) : Integer.parseInt(ids[0]);
            if (!info(other).isEmbedded() || !info(original).isEmbedded()) throw new IllegalStateException("2 つとも eSIM である必要がある");
            DualSimProbe.Watch any = new DualSimProbe.Watch("any");
            DualSimProbe.cm.requestNetwork(DualSimProbe.request(-1), any, DualSimProbe.handler);
            if (DualSimProbe.await(any, original, SystemClock.elapsedRealtime() + 30000) == null) throw new IllegalStateException("モバイル回線が無い");

            log("== 1: データ用でない eSIM(sub" + other + ")を無効にする");
            log("RESULT 1 無効になるまで=" + switchTo(-1, info(other).getPortIndex(), other, false) + "ms / " + state());

            log("== 2: 無効な eSIM を、空きポートで有効にしてデータ用にする");
            long t0 = SystemClock.elapsedRealtime();
            long enabled = switchTo(other, freePort(), other, true);
            log("RESULT 2 有効になるまで=" + enabled + "ms " + online(any, other, t0) + " / " + state());

            log("== 3: 両方有効なまま、元の SIM へ戻す");
            t0 = SystemClock.elapsedRealtime();
            log("RESULT 3 " + online(any, original, t0) + " / " + state());

            log("== 4: もう一度無効にしてから、データ用の eSIM と入れ替えて有効にする(空きポートを使わない)");
            switchTo(-1, info(other).getPortIndex(), other, false);
            t0 = SystemClock.elapsedRealtime();
            enabled = switchTo(other, info(original).getPortIndex(), other, true);
            log("RESULT 4 有効になるまで=" + enabled + "ms 元の SIM は" + (active(original) ? "有効のまま" : "無効になった") + " " + online(any, other, t0) + " / " + state());

            log("== 5: 元へ戻す");
            t0 = SystemClock.elapsedRealtime();
            if (!active(original)) log("有効になるまで=" + switchTo(original, freePort(), original, true) + "ms");
            log("RESULT 5 " + online(any, original, t0) + " / " + state());
            rc = 0;
        } catch (Throwable e) {
            log("ERROR " + e);
            e.printStackTrace(System.out);
        } finally {
            if (args[0].equals("run")) restore(original, args[2], args[3]);
            try { log("end " + state()); } catch (Throwable e) { log("ERROR " + e); }
        }
        System.out.flush();
        System.exit(rc);
    }
}
