package com.secureshield.net

/**
 * Wi-Fi security check (master spec §3.9): encryption strength of the
 * current network and signs of a rogue access point. Pure logic; the Android
 * side (WifiReader) fills [Network]s from WifiManager.
 */
object WifiCheck {
    enum class Security { OPEN, OWE, WEP, WPA, WPA2, WPA3, ENTERPRISE, UNKNOWN }
    enum class Severity { OK, WARN, DANGER }

    data class Network(val ssid: String, val bssid: String, val security: Security, val signal: Int = 0)
    data class Finding(val severity: Severity, val title: String, val detail: String)

    /** Parse an Android scan-result capabilities string ("[WPA2-PSK-CCMP][ESS]"). */
    fun securityOf(capabilities: String): Security {
        val c = capabilities.uppercase()
        return when {
            "EAP" in c -> Security.ENTERPRISE
            "SAE" in c -> Security.WPA3
            "OWE" in c -> Security.OWE
            "WPA2" in c || "RSN" in c -> Security.WPA2
            "WPA" in c -> Security.WPA
            "WEP" in c -> Security.WEP
            c.isBlank() || c.replace("[ESS]", "").replace("[WPS]", "").isBlank() -> Security.OPEN
            else -> Security.UNKNOWN
        }
    }

    /**
     * @param current the connected network
     * @param visible networks from the latest scan (may be empty without location permission)
     * @param captivePortal the system detected a sign-in page
     * @param dnsPrivate Private DNS (DoT) is active
     */
    fun check(current: Network, visible: List<Network>, captivePortal: Boolean, dnsPrivate: Boolean): List<Finding> {
        val out = mutableListOf<Finding>()
        when (current.security) {
            Security.OPEN -> out += Finding(
                Severity.DANGER, "Open network",
                "Anyone nearby can see unencrypted traffic. Turn on the VPN while you use this network.",
            )
            Security.WEP -> out += Finding(
                Severity.DANGER, "Broken encryption (WEP)",
                "WEP can be cracked in minutes. Change the router to WPA2 or WPA3.",
            )
            Security.WPA -> out += Finding(
                Severity.WARN, "Outdated encryption (WPA)",
                "Use WPA2 or WPA3 on the router.",
            )
            Security.OWE -> out += Finding(
                Severity.OK, "Encrypted open network (OWE)",
                "Traffic is encrypted, but anyone can join.",
            )
            Security.UNKNOWN -> out += Finding(Severity.WARN, "Unknown encryption", "Could not read how this network is protected.")
            else -> out += Finding(Severity.OK, "Strong encryption", "${current.security.name.lowercase().replaceFirstChar(Char::uppercase)} protects this network.")
        }
        // Same name, weaker security nearby: classic evil twin.
        val twins = visible.filter {
            it.ssid == current.ssid && it.bssid != current.bssid && it.security != current.security
        }
        if (twins.isNotEmpty()) {
            val weaker = twins.any { rank(it.security) < rank(current.security) }
            out += Finding(
                if (weaker) Severity.DANGER else Severity.WARN,
                "Possible fake access point",
                "Another network called \"${current.ssid}\" uses ${twins.joinToString { it.security.name }} " +
                    "instead of ${current.security.name}. Do not join it.",
            )
        }
        if (current.security == Security.OPEN && captivePortal) {
            out += Finding(Severity.WARN, "Sign-in page", "Only enter details on the portal of a network you trust.")
        }
        if (!dnsPrivate && rank(current.security) <= rank(Security.WPA)) {
            out += Finding(Severity.WARN, "Unprotected DNS", "Turn on the web shield or VPN to keep lookups private.")
        }
        return out
    }

    fun overall(findings: List<Finding>): Severity = findings.maxOfOrNull { it.severity } ?: Severity.OK

    private fun rank(s: Security) = when (s) {
        Security.OPEN -> 0
        Security.WEP -> 1
        Security.UNKNOWN -> 1
        Security.OWE -> 2
        Security.WPA -> 2
        Security.WPA2 -> 3
        Security.ENTERPRISE -> 4
        Security.WPA3 -> 4
    }
}
