package com.secureshield.core

import android.content.Context
import android.net.VpnService
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors

/** Result of a native call: the `value` on success, the `error` text otherwise. */
class CoreResult(val ok: Boolean, val value: Any?, val error: String?) {
    fun obj(): JSONObject? = value as? JSONObject
    fun arr(): JSONArray? = value as? JSONArray

    companion object {
        fun parse(json: String): CoreResult {
            val o = JSONObject(json)
            val ok = o.optBoolean("ok")
            return CoreResult(ok, if (ok) o.opt("value") else null, o.optString("error").ifEmpty { null })
        }
    }
}

/**
 * The process-wide core, opened once on a background thread at process start
 * (cold start: the UI never waits for it; screens show "starting" until [ready]).
 */
object Core {
    private const val TAG = "SecureShield"
    private val opened = CountDownLatch(1)
    private val io = Executors.newSingleThreadExecutor { r -> Thread(r, "core-open") }
    @Volatile var openError: String? = null
        private set

    val ready: Boolean get() = opened.count == 0L && openError == null

    fun start(ctx: Context) {
        val app = ctx.applicationContext
        io.execute {
            try {
                val r = CoreResult.parse(NativeCore.open(app.filesDir.resolve("core").path, "[]"))
                if (!r.ok) openError = r.error
                // First start / app update: the signed baseline shipped in the APK.
                runCatching {
                    app.assets.open("baseline.ssdb").use { NativeCore.installBundle(it.readBytes(), true) }
                }.onFailure { Log.w(TAG, "no baseline bundle: ${it.message}") }
            } catch (t: Throwable) {
                openError = t.message ?: t.toString()
            } finally {
                opened.countDown()
            }
        }
    }

    /** Block (off the main thread) until open finished. */
    fun await(): Boolean {
        opened.await()
        return openError == null
    }

    fun call(name: String, args: JSONObject = JSONObject()): CoreResult {
        if (!await()) return CoreResult(false, null, openError)
        return CoreResult.parse(NativeCore.call(name, args.toString()))
    }

    fun status() = call("status")
    fun checkUrl(url: String) = call("checkUrl", JSONObject().put("url", url))
    fun scanPath(path: String, name: String) =
        call("scanPath", JSONObject().put("path", path).put("name", name))
    fun scanBytes(name: String, data: ByteArray): CoreResult {
        if (!await()) return CoreResult(false, null, openError)
        return CoreResult.parse(NativeCore.scanBytes(name, data))
    }
    fun cloudLookup(hashes: List<String>) =
        call("cloudLookup", JSONObject().put("hashes", JSONArray(hashes)))
    fun account(action: JSONObject) = call("account", action)
    fun tick() = call("tick")
    fun updateDefinitions() = call("updateDefinitions")
    fun setWebSettings(patch: JSONObject) = call("setWebSettings", patch)
    fun vpnGateways() = call("vpnGateways")
    fun vpnChinaMode() = call("vpnChinaMode")
    fun vpnSetChinaMode(on: Boolean) = call("vpnSetChinaMode", JSONObject().put("on", on))
    fun vpnPlan(req: JSONObject) = call("vpnPlan", req)
    fun vpnStart(fd: Int, service: VpnService): CoreResult {
        if (!await()) return CoreResult(false, null, openError)
        return CoreResult.parse(NativeCore.vpnStart(fd, service))
    }
    fun vpnStatus() = call("vpnStatus")
    fun vpnStop() = call("vpnStop")
    fun antitheftPoll() = call("antitheftPoll")
    fun antitheftReport(id: Long, status: String, location: JSONObject?) = call(
        "antitheftReport",
        JSONObject().put("id", id).put("status", status).put("location", location ?: JSONObject.NULL),
    )
}
