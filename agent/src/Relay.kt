package mproxy

import android.net.DnsResolver
import android.net.InetAddresses
import android.net.LocalServerSocket
import android.net.LocalSocket
import android.net.Network
import android.os.CancellationSignal
import android.os.Handler
import android.os.MessageQueue
import android.os.MessageQueue.OnFileDescriptorEventListener.EVENT_INPUT
import android.os.MessageQueue.OnFileDescriptorEventListener.EVENT_OUTPUT
import android.os.Process
import android.system.ErrnoException
import android.system.Os
import android.system.OsConstants.*
import java.io.FileDescriptor
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.nio.ByteBuffer

/**
 * mpxd からの接続を受け、モバイル回線へ中継する。すべて 1 本のスレッドで動き、止まる処理は呼ばない。
 *
 * 要求: [IP の種類と順番 u8][ポート u16][名前の長さ u8][名前]  種類は 4、6、46(v4 が先)、64(v6 が先)
 * 応答: [結果 u8]。0 なら、以後は両方向とも [長さ u16][データ] のフレーム。長さ 0 は終端。
 * 終端が無いまま閉じたら、異常終了。
 */
class Relay(
    private val queue: MessageQueue,
    private val handler: Handler,
    socketName: String,
    private val network: () -> Network?,
    private val bindFailed: (Network, String) -> Unit,
) {
    private val server = LocalServerSocket(socketName)
    private val open = HashSet<Connection>()

    init {
        // 既定のバックログは 50 本。一度にそれより多く来ると、adb がつなげずに拒否される。呼び直すと OS の上限まで広がる
        Os.listen(server.fileDescriptor, Int.MAX_VALUE)
        queue.addOnFileDescriptorEventListener(server.fileDescriptor, EVENT_INPUT) { _, _ ->
            val socket = server.accept()
            val uid = socket.peerCredentials.uid
            if (uid == Process.SHELL_UID || uid == Process.ROOT_UID) open.add(Connection(socket)) else socket.close()
            EVENT_INPUT
        }
    }

    /** その回線を使っている接続を全部閉じる。放っておくと、相手も利用者も切れたことに気づけない。 */
    fun closeAll(of: Network) = open.filter { it.network == of }.forEach { it.abort() }

    private inner class Connection(private val local: LocalSocket) {
        private val lfd: FileDescriptor = local.fileDescriptor
        private var rfd: FileDescriptor? = null
        var network: Network? = null
            private set

        private var closed = false
        private var connected = false
        private var connecting = false
        private var requested = false
        private val dns = CancellationSignal()
        private val targets = ArrayDeque<InetAddress>()
        private var port = 0

        // 上り: 利用者 → 宛先
        private val up: ByteBuffer = ByteBuffer.allocateDirect(BUFFER).apply { limit(0) }
        private var frame = 0
        private var upDone = false
        private var upBlocked = false

        // 下り: 宛先 → 利用者。先頭 2 バイトはフレームの長さ
        private val down: ByteBuffer = ByteBuffer.allocateDirect(BUFFER).apply { limit(0) }
        private var downEof = false
        private var downDone = false

        private var localEvents = 0
        private var remoteEvents = 0
        private val onLocal = MessageQueue.OnFileDescriptorEventListener { _, _ -> guarded { pump() }; localEvents }
        private val onRemote = MessageQueue.OnFileDescriptorEventListener { _, _ ->
            guarded { if (connecting) finishConnect() else pump() }
            remoteEvents
        }

        init {
            Os.fcntlInt(lfd, F_SETFL, Os.fcntlInt(lfd, F_GETFL, 0) or O_NONBLOCK)
            rearm()
        }

        private fun wantLocal(): Int = when {
            closed -> 0
            !connected -> EVENT_INPUT
            else -> (if (!upBlocked) EVENT_INPUT else 0) or (if (down.hasRemaining()) EVENT_OUTPUT else 0)
        }

        private fun wantRemote(): Int = when {
            closed || rfd == null -> 0
            connecting -> EVENT_OUTPUT
            !connected -> 0
            else -> (if (upBlocked) EVENT_OUTPUT else 0) or (if (!downEof && !down.hasRemaining()) EVENT_INPUT else 0)
        }

        private fun rearm() {
            val l = wantLocal()
            val r = wantRemote()
            if (l != localEvents && !closed) listen(lfd, l, onLocal)
            if (r != remoteEvents && !closed) listen(rfd!!, r, onRemote)
            localEvents = l
            remoteEvents = r
        }

        private fun listen(fd: FileDescriptor, events: Int, on: MessageQueue.OnFileDescriptorEventListener) {
            if (events == 0) queue.removeOnFileDescriptorEventListener(fd) else queue.addOnFileDescriptorEventListener(fd, events, on)
        }

        private fun guarded(step: () -> Unit) {
            if (closed) return
            try {
                step()
            } catch (e: Exception) { // 1 つの接続の失敗で、ほかの接続を巻き込まない
                abort()
            }
            rearm()
        }

        private fun pump() {
            if (!requested) return readRequest()
            if (!connected || upDone) expectSilence()
            if (connected && !closed) {
                pumpUp()
                if (!closed) pumpDown()
                if (!closed && upDone && downDone) close()
            }
        }

        /** 何も届かないはずの間も、相手が閉じたことには気づく。 */
        private fun expectSilence() {
            if (fill()) abort()
        }

        private fun readRequest() {
            if (!fill()) return
            if (up.remaining() < 4 || up.remaining() < 4 + (up.get(up.position() + 3).toInt() and 0xff)) return
            requested = true
            val order = up.get().toInt()
            port = up.short.toInt() and 0xffff
            val name = ByteArray(up.get().toInt() and 0xff).also { up.get(it) }.toString(Charsets.US_ASCII)
            val net = network() ?: return refuse(NO_NETWORK)
            network = net
            if (InetAddresses.isNumericAddress(name)) return resolved(order, listOf(InetAddresses.parseNumericAddress(name)))
            DnsResolver.getInstance().query(net, name, DnsResolver.FLAG_EMPTY, { handler.post(it) }, dns,
                object : DnsResolver.Callback<List<InetAddress>> {
                    override fun onAnswer(answer: List<InetAddress>, rcode: Int) = guarded { resolved(order, answer) }
                    override fun onError(error: DnsResolver.DnsException) = guarded { refuse(DNS) }
                })
        }

        private fun resolved(order: Int, answer: List<InetAddress>) {
            val v4 = answer.filterIsInstance<Inet4Address>()
            val v6 = answer.filterIsInstance<Inet6Address>()
            val usable = when (order) { 4 -> v4; 6 -> v6; 46 -> v4 + v6; 64 -> v6 + v4; else -> return refuse(BAD_REQUEST) }
            if (usable.isEmpty()) return refuse(DNS)
            targets.addAll(usable.filter(::isPublic))
            if (targets.isEmpty()) refuse(DENIED) else connectNext(UNREACHABLE)
        }

        private fun connectNext(lastError: Int) {
            rfd?.let { queue.removeOnFileDescriptorEventListener(it); Os.close(it) }
            rfd = null
            remoteEvents = 0
            connecting = false
            val address = targets.removeFirstOrNull() ?: return refuse(lastError)
            val net = network!!
            val fd = Os.socket(if (address is Inet4Address) AF_INET else AF_INET6, SOCK_STREAM or SOCK_NONBLOCK or SOCK_CLOEXEC, 0)
            rfd = fd
            try {
                net.bindSocket(fd)
            } catch (e: java.io.IOException) {
                refuse(NO_NETWORK)
                return bindFailed(net, e.toString())
            }
            Os.setsockoptInt(fd, IPPROTO_TCP, TCP_NODELAY, 1)
            connecting = true
            target = address
            tryConnect()
        }

        private var target: InetAddress? = null

        /** 接続中のソケットにもう一度 connect を呼ぶと、結果が分かる(成功なら何も起きず、失敗ならその理由)。 */
        private fun tryConnect() {
            try {
                Os.connect(rfd!!, target!!, port)
            } catch (e: ErrnoException) {
                when (e.errno) {
                    EINPROGRESS, EALREADY -> return
                    EISCONN -> Unit
                    ECONNREFUSED -> return connectNext(REFUSED)
                    else -> return connectNext(UNREACHABLE)
                }
            }
            connecting = false
            connected = true
            targets.clear()
            Os.write(lfd, byteArrayOf(OK.toByte()), 0, 1)
            pump()
        }

        private fun finishConnect() = tryConnect()

        /** 利用者側から追加で読み込む。読めなければ false。 */
        private fun fill(): Boolean {
            up.compact()
            val n = try { Os.read(lfd, up) } catch (e: ErrnoException) { if (e.errno != EAGAIN) throw e; -1 } finally { up.flip() }
            if (n == 0) abort() // 終端のフレームが無いまま閉じられた
            return n > 0
        }

        private fun pumpUp() {
            upBlocked = false
            repeat(BURST) {
                if (upDone) return
                if (frame == 0) {
                    if (up.remaining() < 2) { if (fill()) return@repeat else return }
                    frame = up.short.toInt() and 0xffff
                    if (frame == 0) {
                        upDone = true
                        return Os.shutdown(rfd!!, SHUT_WR)
                    }
                }
                if (!up.hasRemaining()) { if (fill()) return@repeat else return }
                val end = up.limit()
                up.limit(up.position() + minOf(up.remaining(), frame))
                try {
                    frame -= Os.write(rfd!!, up)
                } catch (e: ErrnoException) {
                    if (e.errno != EAGAIN) throw e
                    upBlocked = true
                } finally {
                    up.limit(end)
                }
                if (upBlocked) return
            }
            upBlocked = true // まだ続きがある。ほかの接続に順番を譲り、書ける知らせで戻ってくる
        }

        private fun pumpDown() {
            repeat(BURST) {
                if (down.hasRemaining()) {
                    try { Os.write(lfd, down) } catch (e: ErrnoException) { if (e.errno != EAGAIN) throw e; return }
                    if (down.hasRemaining()) return
                    if (downEof) { downDone = true; return }
                }
                if (downEof) return
                down.clear().position(2)
                val n = try { Os.read(rfd!!, down) } catch (e: ErrnoException) {
                    down.position(0).limit(0)
                    if (e.errno == EAGAIN) return
                    throw e
                }
                downEof = n == 0
                down.flip()
                down.putShort(0, n.toShort())
            }
        }

        private fun refuse(code: Int) {
            ignoring { Os.write(lfd, byteArrayOf(code.toByte()), 0, 1) }
            close()
        }

        fun abort() {
            rfd?.let { ignoring { Platform.resetOnClose(it) } }
            close()
        }

        private fun close() {
            if (closed) return
            closed = true
            open.remove(this)
            dns.cancel()
            queue.removeOnFileDescriptorEventListener(lfd)
            local.close()
            rfd?.let { queue.removeOnFileDescriptorEventListener(it); ignoring { Os.close(it) } }
            localEvents = 0
            remoteEvents = 0
        }
    }

    private companion object {
        const val BUFFER = 32 * 1024
        const val BURST = 8
        const val OK = 0
        const val NO_NETWORK = 1
        const val DNS = 2
        const val REFUSED = 3
        const val UNREACHABLE = 4
        const val DENIED = 5
        const val BAD_REQUEST = 6

        /** 端末自身や通信会社の内側へ入らせない。 */
        fun isPublic(a: InetAddress): Boolean {
            if (a.isAnyLocalAddress || a.isLoopbackAddress || a.isLinkLocalAddress || a.isSiteLocalAddress || a.isMulticastAddress) return false
            val b = a.address.map { it.toInt() and 0xff }
            return if (a is Inet4Address) !(b[0] == 0 || b[0] == 100 && b[1] in 64..127 || b[0] >= 240)
            else b[0] and 0xfe != 0xfc
        }
    }
}
