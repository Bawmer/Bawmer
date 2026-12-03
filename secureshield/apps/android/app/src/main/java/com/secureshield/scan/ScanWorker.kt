package com.secureshield.scan

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import androidx.core.content.ContextCompat
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters
import com.secureshield.Notifier
import com.secureshield.Prefs
import com.secureshield.core.Core

/** Alert for a threat found in an installed app. */
fun alertApp(ctx: Context, r: AppReport) {
    if (!r.threat) return
    Notifier.alert(
        ctx, r.pkg.hashCode(), "Threat found: ${r.label}",
        "${r.detection ?: r.level}. Open SecureShield to uninstall it.",
    )
}

/**
 * Hourly: scans packages installed or updated since the last run
 * (PackageManager.getChangedPackages) and refreshes the license.
 */
class ScanWorker(ctx: Context, params: WorkerParameters) : CoroutineWorker(ctx, params) {
    override suspend fun doWork(): Result {
        val prefs = Prefs(applicationContext)
        val changed = applicationContext.packageManager.getChangedPackages(prefs.changeSeq)
        if (changed != null) {
            val scanner = AppScanner(applicationContext)
            changed.packageNames.filter { it != applicationContext.packageName }.forEach { pkg ->
                scanner.scan(pkg)?.let { alertApp(applicationContext, it) }
            }
            prefs.changeSeq = changed.sequenceNumber
        }
        Core.tick()
        return Result.success()
    }
}

/**
 * On-install scanning while protection runs: package broadcasts cannot be
 * declared in the manifest since Android 8, so the VPN service registers this.
 */
class PackageEvents : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        val pkg = intent.data?.schemeSpecificPart ?: return
        val pending = goAsync()
        Thread {
            try {
                AppScanner(ctx).scan(pkg)?.let { alertApp(ctx, it) }
            } finally {
                pending.finish()
            }
        }.start()
    }

    companion object {
        fun register(ctx: Context): PackageEvents {
            val r = PackageEvents()
            val f = IntentFilter().apply {
                addAction(Intent.ACTION_PACKAGE_ADDED)
                addAction(Intent.ACTION_PACKAGE_REPLACED)
                addDataScheme("package")
            }
            ContextCompat.registerReceiver(ctx, r, f, ContextCompat.RECEIVER_EXPORTED)
            return r
        }
    }
}
