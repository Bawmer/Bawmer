package com.secureshield

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import com.secureshield.antitheft.AntiTheftWorker
import com.secureshield.core.Core
import com.secureshield.scan.ScanWorker
import com.secureshield.vpn.ShieldVpnService
import java.util.concurrent.TimeUnit

class SecureShieldApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // Native core opens on its own thread: nothing here blocks the first frame.
        Core.start(this)
        Notifier.channels(this)
        schedule(this)
    }

    companion object {
        fun schedule(ctx: Context) {
            val wm = WorkManager.getInstance(ctx)
            val net = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()
            // 15 minutes is WorkManager's floor; the console says so.
            wm.enqueueUniquePeriodicWork(
                "antitheft", ExistingPeriodicWorkPolicy.KEEP,
                PeriodicWorkRequestBuilder<AntiTheftWorker>(15, TimeUnit.MINUTES).setConstraints(net).build(),
            )
            // New/updated apps (getChangedPackages) + license refresh.
            wm.enqueueUniquePeriodicWork(
                "changes", ExistingPeriodicWorkPolicy.KEEP,
                PeriodicWorkRequestBuilder<ScanWorker>(1, TimeUnit.HOURS).build(),
            )
        }
    }
}

/** Reschedules work and restores the shield after a reboot or update. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(ctx: Context, intent: Intent) {
        SecureShieldApp.schedule(ctx)
        if (Prefs(ctx).shieldOn) ShieldVpnService.start(ctx)
    }
}
