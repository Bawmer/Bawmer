package com.secureshield

import android.content.Context
import com.secureshield.call.CallRules

/** Small UI/app settings (security settings live in the core's store). */
class Prefs(ctx: Context) {
    private val p = ctx.applicationContext.getSharedPreferences("secureshield", Context.MODE_PRIVATE)

    var shieldOn: Boolean
        get() = p.getBoolean("shield_on", false)
        set(v) = p.edit().putBoolean("shield_on", v).apply()

    /** "dns" (web shield only) or "wireguard" (Secure VPN). */
    var vpnMode: String
        get() = p.getString("vpn_mode", "dns") ?: "dns"
        set(v) = p.edit().putString("vpn_mode", v).apply()

    var gateway: String?
        get() = p.getString("gateway", null)
        set(v) = p.edit().putString("gateway", v).apply()

    /** Packages that bypass the VPN (per-app rules). */
    var excludedApps: Set<String>
        get() = p.getStringSet("excluded_apps", emptySet()) ?: emptySet()
        set(v) = p.edit().putStringSet("excluded_apps", v).apply()

    var smsCheck: Boolean
        get() = p.getBoolean("sms_check", true)
        set(v) = p.edit().putBoolean("sms_check", v).apply()

    var changeSeq: Int
        get() = p.getInt("change_seq", 0)
        set(v) = p.edit().putInt("change_seq", v).apply()

    var calls: CallRules.Settings
        get() = CallRules.Settings(
            enabled = p.getBoolean("calls_on", true),
            blockHidden = p.getBoolean("calls_hidden", false),
            blocked = p.getStringSet("calls_blocked", emptySet()) ?: emptySet(),
            blockedPrefixes = p.getStringSet("calls_prefixes", emptySet()) ?: emptySet(),
            silenceUnknown = p.getBoolean("calls_silence", false),
        )
        set(s) = p.edit()
            .putBoolean("calls_on", s.enabled).putBoolean("calls_hidden", s.blockHidden)
            .putStringSet("calls_blocked", s.blocked).putStringSet("calls_prefixes", s.blockedPrefixes)
            .putBoolean("calls_silence", s.silenceUnknown).apply()
}
