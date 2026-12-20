package mproxy

import android.annotation.SuppressLint
import android.content.AttributionSource
import android.content.Context
import android.content.ContextWrapper
import android.net.ConnectivityManager
import android.os.Process
import android.system.Os
import java.io.FileDescriptor

/** 後始末の失敗は、後に続く後始末を止めない。 */
inline fun ignoring(step: () -> Unit) {
    try { step() } catch (_: Exception) { }
}

/** 通常のアプリなら起動時に済んでいる準備と、公開されていない API をここだけに集める。 */
@SuppressLint("PrivateApi", "DiscouragedPrivateApi", "BlockedPrivateApi")
object Platform {
    private const val SHELL = "com.android.shell"

    private class ShellContext(base: Context) : ContextWrapper(base) {
        override fun getPackageName() = SHELL
        override fun getOpPackageName() = SHELL
        override fun getApplicationContext(): Context = this
        override fun getAttributionSource(): AttributionSource =
            AttributionSource.Builder(Process.SHELL_UID).setPackageName(SHELL).build()

        /** サービスが持つ Context も差し替える。元のままだと、呼び出し元の名前と UID が食い違って拒否される。 */
        override fun getSystemService(name: String): Any? = super.getSystemService(name)?.also { service ->
            ignoring {
                service.javaClass.getDeclaredField("mContext").apply { isAccessible = true }.set(service, this)
            }
        }
    }

    fun context(): Context {
        val telephony = Class.forName("android.os.TelephonyServiceManager")
        Class.forName("android.telephony.TelephonyFrameworkInitializer")
            .getMethod("setTelephonyServiceManager", telephony)
            .invoke(null, telephony.getConstructor().newInstance())
        val type = Class.forName("android.app.ActivityThread")
        val thread = type.getDeclaredConstructor().apply { isAccessible = true }.newInstance()
        type.getDeclaredField("sCurrentActivityThread").apply { isAccessible = true }.set(null, thread)
        type.getDeclaredField("mSystemThread").apply { isAccessible = true }.setBoolean(thread, true)
        return ShellContext(type.getDeclaredMethod("getSystemContext").invoke(thread) as Context)
    }

    fun setAirplaneMode(cm: ConnectivityManager, on: Boolean) {
        ConnectivityManager::class.java.getMethod("setAirplaneMode", Boolean::class.javaPrimitiveType).invoke(cm, on)
    }

    private val linger: Any = Class.forName("android.system.StructLinger")
        .getConstructor(Int::class.javaPrimitiveType, Int::class.javaPrimitiveType).newInstance(1, 0)
    private val setLinger = Os::class.java.getMethod(
        "setsockoptLinger", FileDescriptor::class.java, Int::class.javaPrimitiveType, Int::class.javaPrimitiveType, linger.javaClass,
    )

    /** 閉じたときに FIN ではなく RST を送らせる。異常終了を、正常な終わりと区別させるため。 */
    fun resetOnClose(fd: FileDescriptor) {
        setLinger.invoke(null, fd, android.system.OsConstants.SOL_SOCKET, android.system.OsConstants.SO_LINGER, linger)
    }
}
