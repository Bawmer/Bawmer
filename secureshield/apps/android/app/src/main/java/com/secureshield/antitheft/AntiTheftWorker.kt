package com.secureshield.antitheft

import android.Manifest
import android.annotation.SuppressLint
import android.app.admin.DevicePolicyManager
import android.content.Context
import android.content.pm.PackageManager
import android.location.Location
import android.location.LocationManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.Build
import android.os.CancellationSignal
import androidx.core.content.ContextCompat
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import com.secureshield.Notifier
import com.secureshield.core.Core
import org.json.JSONObject
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.PI
import kotlin.math.sin

/**
 * Polls the account for anti-theft commands. The core only returns commands
 * whose MAC verifies with this account's sync key (the server cannot forge
 * them), that are fresh and not replayed; rejected ones are reported there.
 */
class AntiTheftWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {
    override suspend fun doWork(): Result {
        val r = Core.antitheftPoll()
        val arr = r.arr() ?: return Result.success() // not signed in / offline
        for (i in 0 until arr.length()) {
            val cmd = Command.parse(arr.getJSONObject(i)) ?: continue
            val (status, location) = runCatching { execute(applicationContext, cmd) }
                .getOrElse { "failed" to null }
            Core.antitheftReport(cmd.id, status, location)
        }
        return Result.success()
    }

    companion object {
        fun execute(ctx: Context, cmd: Command): Pair<String, JSONObject?> {
            val dpm = ctx.getSystemService(DevicePolicyManager::class.java)
            val admin = dpm.isAdminActive(AdminReceiver.component(ctx))
            return when (cmd.kind) {
                Command.Kind.LOCK -> {
                    if (!admin) return "failed" to null
                    if (cmd.message.isNotBlank()) Notifier.alert(ctx, 11, "This phone is locked", cmd.message)
                    dpm.lockNow()
                    "done" to null
                }
                Command.Kind.WIPE -> {
                    if (!admin) return "failed" to null
                    dpm.wipeData(0)
                    "done" to null
                }
                Command.Kind.SIREN -> {
                    siren(ctx, 30)
                    "done" to null
                }
                Command.Kind.LOCATE -> locate(ctx)?.let { "done" to it } ?: ("failed" to null)
            }
        }

        /** Loud two-tone alarm at full alarm volume, even on silent. */
        fun siren(ctx: Context, seconds: Int) {
            val am = ctx.getSystemService(AudioManager::class.java)
            runCatching { am.setStreamVolume(AudioManager.STREAM_ALARM, am.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0) }
            val rate = 22050
            val pcm = ShortArray(rate) { i ->
                val f = if (i < rate / 2) 960.0 else 770.0
                (sin(2 * PI * f * i / rate) * Short.MAX_VALUE * 0.9).toInt().toShort()
            }
            val track = AudioTrack.Builder()
                .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
                .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(rate).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build())
                .setTransferMode(AudioTrack.MODE_STATIC).setBufferSizeInBytes(pcm.size * 2).build()
            track.write(pcm, 0, pcm.size)
            track.setLoopPoints(0, pcm.size, -1)
            track.play()
            Thread.sleep(seconds * 1000L)
            track.stop()
            track.release()
        }

        @SuppressLint("MissingPermission")
        fun locate(ctx: Context): JSONObject? {
            val ok = ContextCompat.checkSelfPermission(ctx, Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED ||
                ContextCompat.checkSelfPermission(ctx, Manifest.permission.ACCESS_COARSE_LOCATION) == PackageManager.PERMISSION_GRANTED
            if (!ok) return null
            val lm = ctx.getSystemService(LocationManager::class.java)
            var fix: Location? = null
            if (Build.VERSION.SDK_INT >= 30) {
                val provider = listOf(LocationManager.FUSED_PROVIDER, LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)
                    .firstOrNull { runCatching { lm.isProviderEnabled(it) }.getOrDefault(false) }
                if (provider != null) {
                    val latch = CountDownLatch(1)
                    lm.getCurrentLocation(provider, CancellationSignal(), ContextCompat.getMainExecutor(ctx)) { fix = it; latch.countDown() }
                    latch.await(30, TimeUnit.SECONDS)
                }
            }
            if (fix == null) {
                fix = lm.getProviders(true).mapNotNull { runCatching { lm.getLastKnownLocation(it) }.getOrNull() }.maxByOrNull { it.time }
            }
            val l = fix ?: return null
            return JSONObject().put("lat", l.latitude).put("lon", l.longitude).put("accuracy", l.accuracy.toDouble()).put("time", l.time / 1000)
        }
    }
}
