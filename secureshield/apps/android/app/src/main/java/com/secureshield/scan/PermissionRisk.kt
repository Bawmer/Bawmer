package com.secureshield.scan

/**
 * Permission risk of an installed app (master spec §3.9): a weighted score of
 * what the app may do, with combinations that typical stalkerware and
 * banking trojans need scored extra. Pure logic; unit-tested.
 */
object PermissionRisk {
    enum class Level { LOW, MEDIUM, HIGH }

    data class Assessment(val score: Int, val level: Level, val reasons: List<String>)

    private val weights = mapOf(
        "android.permission.READ_SMS" to 15,
        "android.permission.RECEIVE_SMS" to 12,
        "android.permission.SEND_SMS" to 15,
        "android.permission.READ_CALL_LOG" to 12,
        "android.permission.PROCESS_OUTGOING_CALLS" to 10,
        "android.permission.RECORD_AUDIO" to 10,
        "android.permission.CAMERA" to 6,
        "android.permission.ACCESS_FINE_LOCATION" to 6,
        "android.permission.ACCESS_BACKGROUND_LOCATION" to 12,
        "android.permission.READ_CONTACTS" to 6,
        "android.permission.SYSTEM_ALERT_WINDOW" to 10,
        "android.permission.BIND_ACCESSIBILITY_SERVICE" to 20,
        "android.permission.BIND_DEVICE_ADMIN" to 15,
        "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE" to 12,
        "android.permission.REQUEST_INSTALL_PACKAGES" to 10,
        "android.permission.MANAGE_EXTERNAL_STORAGE" to 8,
        "android.permission.READ_PHONE_STATE" to 4,
        "android.permission.QUERY_ALL_PACKAGES" to 3,
        "android.permission.PACKAGE_USAGE_STATS" to 8,
    )

    private val labels = mapOf(
        "android.permission.READ_SMS" to "reads your text messages",
        "android.permission.RECEIVE_SMS" to "receives text messages",
        "android.permission.SEND_SMS" to "can send text messages",
        "android.permission.READ_CALL_LOG" to "reads your call history",
        "android.permission.RECORD_AUDIO" to "can use the microphone",
        "android.permission.CAMERA" to "can use the camera",
        "android.permission.ACCESS_BACKGROUND_LOCATION" to "tracks location in the background",
        "android.permission.ACCESS_FINE_LOCATION" to "knows your precise location",
        "android.permission.READ_CONTACTS" to "reads your contacts",
        "android.permission.SYSTEM_ALERT_WINDOW" to "can draw over other apps",
        "android.permission.BIND_ACCESSIBILITY_SERVICE" to "can read and control the screen (accessibility)",
        "android.permission.BIND_DEVICE_ADMIN" to "asks for device administrator rights",
        "android.permission.BIND_NOTIFICATION_LISTENER_SERVICE" to "reads all notifications",
        "android.permission.REQUEST_INSTALL_PACKAGES" to "can install other apps",
        "android.permission.MANAGE_EXTERNAL_STORAGE" to "can read all files",
        "android.permission.PACKAGE_USAGE_STATS" to "sees which apps you use",
    )

    /**
     * @param granted permissions the app holds (or requests, for services it declares)
     * @param system preinstalled system app (scored down: the vendor vouches for it)
     * @param fromStore installed by a known app store
     */
    fun assess(granted: Collection<String>, system: Boolean, fromStore: Boolean): Assessment {
        val set = granted.toSet()
        var score = set.sumOf { weights[it] ?: 0 }
        val reasons = set.mapNotNull { labels[it] }.sorted().toMutableList()
        val sms = "android.permission.READ_SMS" in set || "android.permission.RECEIVE_SMS" in set
        val overlay = "android.permission.SYSTEM_ALERT_WINDOW" in set
        val a11y = "android.permission.BIND_ACCESSIBILITY_SERVICE" in set
        if (sms && (overlay || a11y)) {
            score += 25
            reasons.add(0, "can intercept one-time codes and overlay other apps (banking-trojan pattern)")
        }
        if ("android.permission.RECORD_AUDIO" in set && "android.permission.ACCESS_BACKGROUND_LOCATION" in set &&
            ("android.permission.READ_SMS" in set || "android.permission.READ_CALL_LOG" in set)
        ) {
            score += 30
            reasons.add(0, "can track location, listen and read messages (stalkerware pattern)")
        }
        if (!fromStore && !system && score > 0) {
            score += 10
            reasons.add("installed from outside an app store")
        }
        if (system) score /= 3
        val level = when {
            score >= 60 -> Level.HIGH
            score >= 30 -> Level.MEDIUM
            else -> Level.LOW
        }
        return Assessment(score, level, reasons)
    }

    /** Installer packages treated as app stores. */
    val stores = setOf(
        "com.android.vending", "com.amazon.venezia", "com.sec.android.app.samsungapps",
        "com.huawei.appmarket", "org.fdroid.fdroid", "com.xiaomi.market", "com.google.android.packageinstaller.store",
    )
}
