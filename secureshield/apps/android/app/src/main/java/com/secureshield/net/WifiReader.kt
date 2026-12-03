package com.secureshield.net

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.wifi.WifiInfo
import android.net.wifi.WifiManager
import android.os.Build
import androidx.core.content.ContextCompat

/** Reads the current Wi-Fi network and the last scan for [WifiCheck]. */
object WifiReader {
    data class Result(val connected: Boolean, val network: WifiCheck.Network?, val findings: List<WifiCheck.Finding>)

    fun read(ctx: Context): Result {
        val cm = ctx.getSystemService(ConnectivityManager::class.java)
        val wm = ctx.applicationContext.getSystemService(WifiManager::class.java)
        val net = cm.activeNetwork
        val caps = net?.let { cm.getNetworkCapabilities(it) }
        if (caps == null || !caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)) return Result(false, null, emptyList())
        val info: WifiInfo? = if (Build.VERSION.SDK_INT >= 31) caps.transportInfo as? WifiInfo
        else @Suppress("DEPRECATION") wm.connectionInfo
        val ssid = info?.ssid?.trim('"')?.takeUnless { it == WifiManager.UNKNOWN_SSID.trim('<', '>') || it.startsWith("<") } ?: "Wi-Fi"
        val bssid = info?.bssid ?: ""
        val locOk = ContextCompat.checkSelfPermission(ctx, Manifest.permission.ACCESS_FINE_LOCATION) == PackageManager.PERMISSION_GRANTED
        val visible = if (locOk) runCatching {
            wm.scanResults.map {
                @Suppress("DEPRECATION")
                val name = if (Build.VERSION.SDK_INT >= 33) it.wifiSsid?.toString()?.trim('"') ?: "" else it.SSID
                WifiCheck.Network(name, it.BSSID ?: "", WifiCheck.securityOf(it.capabilities ?: ""), it.level)
            }
        }.getOrDefault(emptyList()) else emptyList()
        val security = if (Build.VERSION.SDK_INT >= 31 && info != null) fromType(info.currentSecurityType)
        else visible.firstOrNull { it.bssid.equals(bssid, true) }?.security ?: WifiCheck.Security.UNKNOWN
        val current = WifiCheck.Network(ssid, bssid, security)
        val captive = caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_CAPTIVE_PORTAL)
        val privateDns = Build.VERSION.SDK_INT >= 28 && cm.getLinkProperties(net)?.isPrivateDnsActive == true
        return Result(true, current, WifiCheck.check(current, visible, captive, privateDns))
    }

    private fun fromType(t: Int): WifiCheck.Security = when (t) {
        WifiInfo.SECURITY_TYPE_OPEN -> WifiCheck.Security.OPEN
        WifiInfo.SECURITY_TYPE_WEP -> WifiCheck.Security.WEP
        WifiInfo.SECURITY_TYPE_PSK -> WifiCheck.Security.WPA2
        WifiInfo.SECURITY_TYPE_SAE -> WifiCheck.Security.WPA3
        WifiInfo.SECURITY_TYPE_OWE -> WifiCheck.Security.OWE
        WifiInfo.SECURITY_TYPE_EAP, WifiInfo.SECURITY_TYPE_EAP_WPA3_ENTERPRISE,
        WifiInfo.SECURITY_TYPE_EAP_WPA3_ENTERPRISE_192_BIT -> WifiCheck.Security.ENTERPRISE
        else -> WifiCheck.Security.UNKNOWN
    }
}
