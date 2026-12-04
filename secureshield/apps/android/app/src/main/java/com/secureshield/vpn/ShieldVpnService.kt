package com.secureshield.vpn

import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import com.secureshield.Notifier
import com.secureshield.Prefs
import com.secureshield.R
import com.secureshield.core.Core
import com.secureshield.scan.PackageEvents
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit

/**
 * Web shield (DNS-only) and Secure VPN (WireGuard) on one VpnService.
 * Kill switch: if the tunnel drops, the interface stays up and traffic stops
 * (fail closed); with Android's "Always-on VPN" + "Block connections without
 * VPN" this also covers the time the app is not running.
 */
class ShieldVpnService : VpnService() {
    private val worker = Executors.newSingleThreadScheduledExecutor { Thread(it, "vpn-control") }
    private var monitor: ScheduledFuture<*>? = null
    private var packages: PackageEvents? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP) {
            worker.execute { shutdown() }
            return START_NOT_STICKY
        }
        foreground("Starting protection…")
        // A null intent is a restart by the system or Always-on VPN.
        worker.execute { connect() }
        return START_STICKY
    }

    private fun systemDns(): List<String> {
        val cm = getSystemService(ConnectivityManager::class.java)
        val lp = cm.activeNetwork?.let { cm.getLinkProperties(it) } ?: return emptyList()
        return lp.dnsServers.filterIsInstance<Inet4Address>().mapNotNull { it.hostAddress }
    }

    private fun connect() {
        val prefs = Prefs(this)
        Core.vpnStop()
        val req = JSONObject().put("mode", prefs.vpnMode).put("upstreams", JSONArray(systemDns()))
        prefs.gateway?.let { req.put("gateway", it) }
        val plan = Core.vpnPlan(req)
        val p = plan.obj()
        if (!plan.ok || p == null) {
            fail("Could not start: ${plan.error}")
            return
        }
        val b = Builder().setSession(getString(R.string.app_name)).setMtu(p.getInt("mtu"))
            .addAddress(p.getString("address"), p.getInt("prefix"))
        // WireGuard mode: IPv6 goes into the interface and is dropped there (no leak).
        p.optString("address6").takeIf { it.isNotEmpty() && it != "null" }?.let { b.addAddress(it, 128) }
            .setBlocking(false)
        val routes = p.getJSONArray("routes")
        for (i in 0 until routes.length()) {
            val (addr, len) = routes.getString(i).split('/')
            b.addRoute(addr, len.toInt())
        }
        val dns = p.getJSONArray("dns")
        for (i in 0 until dns.length()) b.addDnsServer(dns.getString(i))
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) b.setMetered(false)
        try {
            if (p.getString("mode") == "dns") {
                // DNS-only: our own forwarding sockets must not loop back in.
                b.addDisallowedApplication(packageName)
            }
            for (pkg in prefs.excludedApps) {
                runCatching { b.addDisallowedApplication(pkg) }
            }
        } catch (e: Exception) {
            Log.w("SecureShield", "per-app rule: ${e.message}")
        }
        val pfd: ParcelFileDescriptor = b.establish() ?: run {
            fail("VPN permission was withdrawn")
            return
        }
        // Ownership of the descriptor passes to the native side.
        val r = Core.vpnStart(pfd.detachFd(), this)
        if (!r.ok) {
            fail("Could not start: ${r.error}")
            return
        }
        foreground(if (p.getString("mode") == "dns") "Web shield on" else "Secure VPN: ${p.optString("gateway_name")}")
        packages = PackageEvents.register(this)
        monitor?.cancel(false)
        monitor = worker.scheduleWithFixedDelay({ check() }, 5, 5, TimeUnit.SECONDS)
    }

    private fun check() {
        val s = Core.vpnStatus().obj() ?: return
        if (s.optString("stopped") == "quota_exhausted") {
            Prefs(this).vpnMode = "dns"
            Notifier.alert(this, 7, "Free VPN data used up", "This month's VPN data is used. The web shield stays on.")
            connect()
        }
    }

    private fun fail(msg: String) {
        Log.w("SecureShield", msg)
        Notifier.alert(this, 6, "Protection is off", msg)
        shutdown()
    }

    private fun shutdown() {
        monitor?.cancel(false)
        packages?.let { runCatching { unregisterReceiver(it) } }
        packages = null
        Core.vpnStop()
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onRevoke() {
        Prefs(this).shieldOn = false
        worker.execute { shutdown() }
    }

    override fun onDestroy() {
        worker.execute { Core.vpnStop() }
        worker.shutdown()
        super.onDestroy()
    }

    private fun foreground(text: String) {
        val n = NotificationCompat.Builder(this, Notifier.SHIELD)
            .setSmallIcon(R.drawable.ic_stat).setContentTitle(getString(R.string.app_name))
            .setContentText(text).setOngoing(true).setContentIntent(Notifier.openApp(this)).build()
        ServiceCompat.startForeground(
            this, 1, n,
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0,
        )
    }

    companion object {
        const val ACTION_STOP = "com.secureshield.vpn.STOP"

        fun start(ctx: Context) {
            ctx.startForegroundService(Intent(ctx, ShieldVpnService::class.java))
        }

        fun stop(ctx: Context) {
            ctx.startService(Intent(ctx, ShieldVpnService::class.java).setAction(ACTION_STOP))
        }
    }
}
