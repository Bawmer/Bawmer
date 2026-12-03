package com.secureshield.sms

import android.app.Notification
import android.provider.Telephony
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import com.secureshield.Notifier
import com.secureshield.Prefs
import com.secureshield.core.Core
import java.util.concurrent.Executors

/**
 * Phishing SMS filter (master spec §3.9) without SMS permissions: reads the
 * text of message notifications (default SMS app and common messengers),
 * checks every link with the web shield and warns on a blocked one. Nothing
 * leaves the phone unless cloud reputation is on.
 */
class MessageListener : NotificationListenerService() {
    private val exec = Executors.newSingleThreadExecutor()
    private val seen = LinkedHashSet<String>()

    private fun isMessaging(pkg: String): Boolean =
        pkg == Telephony.Sms.getDefaultSmsPackage(this) || pkg in messengers

    override fun onNotificationPosted(sbn: StatusBarNotification) {
        if (!Prefs(this).smsCheck || !isMessaging(sbn.packageName)) return
        val ex = sbn.notification.extras
        val text = listOfNotNull(
            ex.getCharSequence(Notification.EXTRA_TEXT),
            ex.getCharSequence(Notification.EXTRA_BIG_TEXT),
        ).joinToString("\n")
        val links = LinkExtractor.extract(text)
        if (links.isEmpty()) return
        exec.execute {
            for (link in links) {
                synchronized(seen) {
                    if (!seen.add(link)) return@execute
                    if (seen.size > 500) seen.remove(seen.first())
                }
                val v = Core.checkUrl(link).obj() ?: continue
                if (v.optString("action") == "block" || v.optString("action") == "warn") {
                    Notifier.alert(
                        this, link.hashCode(), "Dangerous link in a message",
                        "${v.optString("host")}: ${v.optString("reason")}. Don't open it or reply.",
                    )
                }
            }
        }
    }

    override fun onDestroy() {
        exec.shutdown()
        super.onDestroy()
    }

    companion object {
        val messengers = setOf(
            "com.google.android.apps.messaging", "com.samsung.android.messaging",
            "com.whatsapp", "org.telegram.messenger", "org.thoughtcrime.securesms",
            "com.facebook.orca", "com.viber.voip",
        )
    }
}
