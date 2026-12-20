package mproxy

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Handler
import android.os.Looper
import android.os.MessageQueue.OnFileDescriptorEventListener.EVENT_INPUT
import android.system.Os
import android.telephony.ServiceState
import android.telephony.TelephonyCallback
import android.telephony.TelephonyManager
import org.json.JSONArray
import org.json.JSONObject
import java.io.FileDescriptor
import kotlin.system.exitProcess

/**
 * スマホ側の常駐。判断はせず、OS の通知を標準出力へ 1 行 1 件の JSON で報告し、標準入力の指示に従う。
 * 標準入力が閉じたら(mpxd が落ちた、USB が抜けた)、切った回線を復帰させて終わる。
 * 閉じたことが伝わらない場合に備え、切る指示には上限の時間が付く。過ぎたら自分で戻す。
 * 引数: <待ち受ける抽象ソケットの名前>
 */
private const val PROTOCOL = 1
private val METHODS = listOf("airplane", "data")

private fun report(type: String, vararg fields: Pair<String, Any?>) {
    val json = JSONObject().put("t", type)
    fields.forEach { (k, v) -> json.put(k, v) }
    println(json)
}

private class Agent(context: Context, socketName: String) {
    private val looper = Looper.myLooper()!!
    private val handler = Handler(looper)
    private val cm = context.getSystemService(ConnectivityManager::class.java)
    private val tm = context.getSystemService(TelephonyManager::class.java)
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
            override fun onAvailable(network: Network) {
                if (callback !== this) return
                current?.let { if (it != network) lost(it) }
                current = network
                addresses = emptySet()
                report("net_up", "net" to network.networkHandle)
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
        if (!tm.isDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER)) already.put("data")
        report("hello", "protocol" to PROTOCOL, "cut" to already, "sim" to tm.simOperator)
        request()
    }

    fun start() {
        tm.registerTelephonyCallback({ handler.post(it) }, Radio())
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

    private fun command(c: JSONObject) {
        val method = METHODS.first { it == c.getString("method") } // 期限の目印にするので、同じ実体を使う
        try {
            when (c.getString("c")) {
                "cut" -> {
                    val limit = c.getLong("limit_ms")
                    handler.removeCallbacksAndMessages(method)
                    handler.postDelayed({
                        report("log", "message" to "no restore within $limit ms; restoring $method")
                        restore(method)
                    }, method, limit)
                    cut.add(method)
                    switch(method, off = true)
                }
                "restore" -> restore(method)
                else -> error("unknown command")
            }
        } catch (e: Exception) {
            report("command_failed", "method" to method, "message" to "${(e as? java.lang.reflect.InvocationTargetException)?.cause ?: e}")
        }
    }

    private fun restore(method: String) {
        switch(method, off = false)
        cut.remove(method)
        handler.removeCallbacksAndMessages(method)
    }

    private fun switch(method: String, off: Boolean) = when (method) {
        "airplane" -> Platform.setAirplaneMode(cm, off)
        "data" -> tm.setDataEnabledForReason(TelephonyManager.DATA_ENABLED_REASON_USER, !off)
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
