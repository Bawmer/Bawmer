package com.secureshield

import com.secureshield.antitheft.Command
import com.secureshield.call.CallRules
import com.secureshield.clean.Cleaner
import com.secureshield.net.WifiCheck
import com.secureshield.net.WifiCheck.Security
import com.secureshield.scan.PermissionRisk
import com.secureshield.sms.LinkExtractor
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PermissionRiskTest {
    private val p = "android.permission."

    @Test fun bankingTrojanPatternIsHigh() {
        val a = PermissionRisk.assess(listOf("${p}READ_SMS", "${p}SYSTEM_ALERT_WINDOW", "${p}BIND_ACCESSIBILITY_SERVICE"), system = false, fromStore = false)
        assertEquals(PermissionRisk.Level.HIGH, a.level)
        assertTrue(a.reasons.first().contains("banking-trojan"))
        assertTrue(a.reasons.contains("installed from outside an app store"))
    }

    @Test fun stalkerwarePatternAndSystemDiscount() {
        val perms = listOf("${p}RECORD_AUDIO", "${p}ACCESS_BACKGROUND_LOCATION", "${p}READ_CALL_LOG")
        val user = PermissionRisk.assess(perms, system = false, fromStore = true)
        assertTrue(user.reasons.first().contains("stalkerware"))
        assertEquals(PermissionRisk.Level.HIGH, user.level)
        val sys = PermissionRisk.assess(perms, system = true, fromStore = false)
        assertEquals(user.score / 3, sys.score)
    }

    @Test fun harmlessAppIsLow() {
        val a = PermissionRisk.assess(listOf("${p}INTERNET", "${p}VIBRATE"), system = false, fromStore = true)
        assertEquals(0, a.score)
        assertEquals(PermissionRisk.Level.LOW, a.level)
    }
}

class WifiCheckTest {
    @Test fun parsesCapabilities() {
        assertEquals(Security.WPA2, WifiCheck.securityOf("[WPA2-PSK-CCMP][RSN-PSK-CCMP][ESS]"))
        assertEquals(Security.WPA3, WifiCheck.securityOf("[RSN-SAE-CCMP][ESS]"))
        assertEquals(Security.ENTERPRISE, WifiCheck.securityOf("[WPA2-EAP-CCMP][ESS]"))
        assertEquals(Security.OPEN, WifiCheck.securityOf("[ESS]"))
        assertEquals(Security.WEP, WifiCheck.securityOf("[WEP][ESS]"))
        assertEquals(Security.OWE, WifiCheck.securityOf("[RSN-OWE-CCMP][ESS]"))
    }

    @Test fun openNetworkIsDangerAndEvilTwinDetected() {
        val home = WifiCheck.Network("Home", "aa", Security.WPA2)
        val twin = WifiCheck.Network("Home", "bb", Security.OPEN)
        val f = WifiCheck.check(home, listOf(home, twin), captivePortal = false, dnsPrivate = false)
        assertEquals(WifiCheck.Severity.DANGER, WifiCheck.overall(f))
        assertTrue(f.any { it.title.contains("fake access point") })
        val ok = WifiCheck.check(home, listOf(home), captivePortal = false, dnsPrivate = false)
        assertEquals(WifiCheck.Severity.OK, WifiCheck.overall(ok))
        val open = WifiCheck.check(WifiCheck.Network("Cafe", "cc", Security.OPEN), emptyList(), true, false)
        assertEquals(WifiCheck.Severity.DANGER, WifiCheck.overall(open))
        assertTrue(open.any { it.title == "Sign-in page" } && open.any { it.title == "Unprotected DNS" })
    }
}

class LinkExtractorTest {
    @Test fun findsLinksNotFiles() {
        val t = "Your parcel is held: https://dhl-redelivery.top/x?id=1. Or visit www.example.org, see report.pdf and bit.ly/3abc!"
        assertEquals(listOf("https://dhl-redelivery.top/x?id=1", "www.example.org", "bit.ly/3abc"), LinkExtractor.extract(t))
        assertTrue(LinkExtractor.extract("no links here, e.g. nothing").isEmpty())
    }
}

class CallRulesTest {
    @Test fun decisions() {
        val s = CallRules.Settings(blocked = setOf("+44 20 7946 0000"), blockedPrefixes = setOf("+1900"), blockHidden = true)
        assertEquals(CallRules.Action.REJECT, CallRules.decide("+442079460000", false, s))
        assertEquals(CallRules.Action.REJECT, CallRules.decide("001900555", false, s))
        assertEquals(CallRules.Action.REJECT, CallRules.decide(null, false, s))
        assertEquals(CallRules.Action.ALLOW, CallRules.decide("+442079460000", true, s))
        assertEquals(CallRules.Action.ALLOW, CallRules.decide("+33123", false, s))
        assertEquals(CallRules.Action.SILENCE, CallRules.decide("+33123", false, s.copy(silenceUnknown = true)))
        assertEquals(CallRules.Action.ALLOW, CallRules.decide(null, false, s.copy(enabled = false)))
    }
}

class CommandTest {
    @Test fun parse() {
        val c = Command.parse(JSONObject("""{"id":7,"kind":"lock","message":"Call me","nonce":"x"}"""))!!
        assertEquals(Command(7, Command.Kind.LOCK, "Call me"), c)
        assertNull(Command.parse(JSONObject("""{"id":7,"kind":"format"}""")))
        assertNull(Command.parse(JSONObject("""{"kind":"wipe"}""")))
    }
}

class CleanerRulesTest {
    private val now = 1_800_000_000_000L
    private val old = now - 3 * 86_400_000L
    private val fresh = now - 3_600_000L

    @Test fun onlyOldJunkIsMatched() {
        assertEquals(Cleaner.Kind.INSTALLER, Cleaner.classify("Game.APK", old, now))
        assertEquals(Cleaner.Kind.PARTIAL, Cleaner.classify("film.mp4.crdownload", old, now))
        assertEquals(Cleaner.Kind.TEMP, Cleaner.classify("Thumbs.db", old, now))
        assertNull("still installing", Cleaner.classify("Game.apk", fresh, now))
        for (keep in listOf("photo.jpg", "invoice.pdf", "song.mp3", "notes.txt", "backup.zip", "server.log")) {
            assertNull(keep, Cleaner.classify(keep, old, now))
        }
    }
}
