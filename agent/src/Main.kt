package mproxy

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.TelephonyNetworkSpecifier
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.MessageQueue.OnFileDescriptorEventListener.EVENT_INPUT
import android.system.Os
import android.telephony.ServiceState
import android.telephony.SubscriptionManager
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import android.telephony.euicc.EuiccManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.FileDescriptor
import kotlin.system.exitProcess

/**
 * スマホ側の常駐。判断はせず、OS の通知を標準出力へ 1 行 1 件の JSON で報告し、標準入力の指示に従う。
 * 標準入力が閉じたら(mpxd が落ちた、USB が抜けた)、切った回線を復帰させて終わる。
 * 閉じたことが伝わらない場合に備え、切る指示には上限の時間が付く。過ぎたら自分で戻す。
 * 使う SIM は指示で決まる。有効でない eSIM なら、有効にしてからデータ用にする。
 * 引数: <待ち受ける抽象ソケットの名前>。`--sims` なら、SIM の一覧を 1 行出して終わる。
 */
private const val PROTOCOL = 2
private val METHODS = listOf("airplane", "data")

private fun report(type: String, vararg fields: Pair<String, Any?>) {
    val json = JSONObject().put("t", type)
    fields.forEach { (k, v) -> json.put(k, v) }
    println(json)
}

/** このスマホに保存されている SIM。有効でない eSIM も含む。電話番号などの識別子は出さない。 */
private fun sims(subs: SubscriptionManager) = JSONArray().apply {
    for (s in Platform.storedSubscriptions(subs)) {
        put(JSONObject().put("id", s.subscriptionId).put("name", s.displayName?.toString().orEmpty()).put("carrier", s.carrierId)
            .put("embedded", s.isEmbedded).put("active", subs.isActiveSubscriptionId(s.subscriptionId)))
    }
}

private fun dataSim() = SubscriptionManager.getDefaultDataSubscriptionId().takeIf { it != SubscriptionManager.INVALID_SUBSCRIPTION_ID }

private class Agent(private val context: Context, socketName: String) {
    private val looper = Looper.myLooper()!!
    private val handler = Handler(looper)
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val tm = context.getSystemService(TelephonyManager::class.java)
    private val subs = context.getSystemService(SubscriptionManager::class.java)
    private val euicc = context.getSystemService(EuiccManager::class.java)
    /** 有効になるのを待っている eSIM。 */
    private var selecting: Int? = null
    private var current: Network? = null
    private var addresses: Set<String> = emptySet()
    private var radioOff: Boolean? = null
    private val cut = HashSet<String>()
    private val input = StringBuilder()

    private val relay = Relay(looper.queue, handler, socketName, { current }, { net, why ->
        // 通知なしに利用権を取り上げる端末がある。失ったものとして扱い、再要求する
        report("log", "message" to "bind failed: $why")
        if (current == net) { lost(net); request() }
    })

    private val request = NetworkRequest.Builder()
        .addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
        .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
        .build()

    private var callback: ConnectivityManager.NetworkCallback? = null

    private fun request() {
        callback?.let(cm::unregisterNetworkCallback)
        callback = object : ConnectivityManager.NetworkCallback() {
            // どの SIM の回線かは、最初の onCapabilitiesChanged で分かる。onAvailable の直後に必ず来る
            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                if (callback !== this || current == network) return
                current?.let(::lost)
                current = network
                addresses = emptySet()
                val sim = (capabilities.networkSpecifier as? TelephonyNetworkSpecifier)?.subscriptionId
                report("net_up", "net" to network.networkHandle, "sim" to sim)
            }

            override fun onLost(network: Network) { if (callback === this && current == network) lost(network) }

            override fun onLinkPropertiesChanged(network: Network, properties: LinkProperties) {
                if (callback !== this || current != network) return
                val now = properties.linkAddresses.mapNotNull { it.address.hostAddress }.toSet()
                if (addresses.isNotEmpty() && now != addresses) report("net_changed", "net" to network.networkHandle)
                addresses = now
            }
        }.also { cm.requestNetwork(request, it, handler) }
    }

    private fun lost(network: Network) {
        current = null
        relay.closeAll(network)
        report("net_down", "net" to network.networkHandle)
    }

    private inner class Radio : TelephonyCallback(), TelephonyCallback.ServiceStateListener {
        override fun onServiceStateChanged(state: ServiceState) {
            val off = state.state == ServiceState.STATE_POWER_OFF
            if (off == radioOff) return
            val first = radioOff == null
            radioOff = off
            if (first) hello(off) else report(if (off) "radio_off" else "radio_on")
        }
    }

    /** 最初の無線の状態が分かってから準備完了を報告する。前回切ったままなら、何を戻せばよいかも伝える。 */
    private fun hello(radioOff: Boolean) {
        val already = JSONArray()
        if (radioOff) already.put("airplane")
        if (!dataPhone().isDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER)) already.put("data")
        report("hello", "protocol" to PROTOCOL, "cut" to already, "sims" to sims(subs), "data_sim" to dataSim())
        request()
    }

    fun start() {
        tm.registerTelephonyCallback({ handler.post(it) }, Radio())
        subs.addOnSubscriptionsChangedListener({ handler.post(it) }, object : SubscriptionManager.OnSubscriptionsChangedListener() {
            override fun onSubscriptionsChanged() {
                val sim = selecting?.takeIf(subs::isActiveSubscriptionId) ?: return
                guarded("select") { select(sim) }
            }
        })
        val buffer = ByteArray(4096)
        looper.queue.addOnFileDescriptorEventListener(FileDescriptor.`in`, EVENT_INPUT) { fd, _ ->
            val n = runCatching { Os.read(fd, buffer, 0, buffer.size) }.getOrDefault(0)
            if (n == 0) shutdown(0)
            input.append(String(buffer, 0, n, Charsets.UTF_8))
            while (true) {
                val end = input.indexOf("\n")
                if (end < 0) break
                val line = input.substring(0, end)
                input.delete(0, end + 1)
                command(JSONObject(line))
            }
            EVENT_INPUT
        }
    }

    private fun command(c: JSONObject) = guarded(c.optString("c")) {
        when (c.getString("c")) {
            "select" -> select(c.getInt("sim"))
            "cut" -> {
                val method = method(c)
                val limit = c.getLong("limit_ms")
                handler.removeCallbacksAndMessages(method)
                handler.postDelayed({
                    report("log", "message" to "no restore within $limit ms; restoring $method")
                    restore(method)
                }, method, limit)
                cut.add(method)
                switch(method, off = true)
            }
            "restore" -> restore(method(c))
            else -> error("unknown command")
        }
    }

    private fun method(c: JSONObject) = METHODS.first { it == c.getString("method") } // 期限の目印にするので、同じ実体を使う

    private inline fun guarded(what: String, step: () -> Unit) {
        try {
            step()
        } catch (e: Exception) {
            report("command_failed", "message" to "$what: ${(e as? java.lang.reflect.InvocationTargetException)?.cause ?: e}")
        }
    }

    /**
     * sim をデータ用にする。有効でない eSIM なら先に有効にし、SIM の一覧の変化の通知で続きを行う。
     * 空きポートが無ければ、今のデータ用の eSIM と入れ替える。ほかの SIM には触らない。
     */
    private fun select(sim: Int) {
        val stored = Platform.storedSubscriptions(subs).firstOrNull { it.subscriptionId == sim } ?: error("sim $sim is not on this phone")
        if (!subs.isActiveSubscriptionId(sim)) {
            if (!stored.isEmbedded) error("sim $sim is not inserted")
            selecting = sim
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
                @Suppress("DEPRECATION") euicc.switchToSubscription(sim, result)
                return
            }
            val ports = tm.uiccCardsInfo.filter { it.isEuicc }.maxOfOrNull { it.ports.size } ?: 0
            val port = (0 until ports).firstOrNull(euicc::isSimPortAvailable)
                ?: dataSim()?.let(subs::getActiveSubscriptionInfo)?.takeIf { it.isEmbedded }?.portIndex
                ?: error("no eSIM port for sim $sim")
            euicc.switchToSubscription(sim, port, result)
            return
        }
        selecting = null
        // 片方だけでは、SIM の設定の状態によって替わらないことがある
        tm.createForSubscriptionId(sim).setDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER, true)
        Platform.setDefaultDataSubscription(subs, sim)
    }

    /** eSIM の操作の結果の送り先。受け取る手段が無いので、完了は SIM の一覧の変化で知る。 */
    private val result by lazy {
        PendingIntent.getBroadcast(context, 0, Intent("mproxy.esim.result").setPackage(Platform.SHELL), PendingIntent.FLAG_IMMUTABLE)
    }

    /** 既定の TelephonyManager は通話用の SIM を指す。データのオン・オフは、データ用の SIM に対して行う。 */
    private fun dataPhone() = dataSim()?.let(tm::createForSubscriptionId) ?: tm

    private fun restore(method: String) {
        switch(method, off = false)
        cut.remove(method)
        handler.removeCallbacksAndMessages(method)
    }

    private fun switch(method: String, off: Boolean) = when (method) {
        "airplane" -> Platform.setAirplaneMode(cm, off)
        "data" -> dataPhone().setDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER, !off)
        else -> error("unknown method")
    }

    fun shutdown(code: Int): Nothing {
        cut.forEach { ignoring { switch(it, off = false) } }
        exitProcess(code)
    }
}

@Suppress("DEPRECATION") // アプリではないので、自分で用意する
fun main(args: Array<String>) {
    Looper.prepareMainLooper()
    if (args.single() == "--sims") {
        val subs = Platform.context().getSystemService(SubscriptionManager::class.java)
        println(JSONObject().put("sims", sims(subs)).put("data_sim", dataSim()))
        exitProcess(0)
    }
    val agent = Agent(Platform.context(), args.single())
    try {
        agent.start()
        Looper.loop()
    } catch (e: Throwable) {
        // 想定外の失敗では続けず、切った回線を復帰させて終わる。mpxd が起動し直す
        ignoring { report("log", "message" to e.stackTraceToString()) }
    }
    agent.shutdown(1)
}
