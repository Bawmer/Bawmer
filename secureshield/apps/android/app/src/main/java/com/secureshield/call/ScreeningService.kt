package com.secureshield.call

import android.net.Uri
import android.os.Build
import android.provider.ContactsContract
import android.telecom.Call
import android.telecom.CallScreeningService
import com.secureshield.Notifier
import com.secureshield.Prefs

/** Call filter (needs the call-screening role, granted in Settings). */
class ScreeningService : CallScreeningService() {
    override fun onScreenCall(details: Call.Details) {
        // Before Android 10 only the default dialer may screen, and only incoming calls.
        if (Build.VERSION.SDK_INT >= 29 && details.callDirection != Call.Details.DIRECTION_INCOMING) {
            respondToCall(details, CallResponse.Builder().build())
            return
        }
        val number = details.handle?.schemeSpecificPart
        val contact = number != null && inContacts(number)
        val action = CallRules.decide(number, contact, Prefs(this).calls)
        val b = CallResponse.Builder()
        when (action) {
            CallRules.Action.REJECT -> b.setDisallowCall(true).setRejectCall(true).setSkipCallLog(false).setSkipNotification(true)
            CallRules.Action.SILENCE -> if (Build.VERSION.SDK_INT >= 29) b.setSilenceCall(true)
            CallRules.Action.ALLOW -> {}
        }
        respondToCall(details, b.build())
        if (action == CallRules.Action.REJECT) {
            Notifier.alert(this, 9, "Call blocked", "Blocked a call from ${number ?: "a hidden number"}.")
        }
    }

    private fun inContacts(number: String): Boolean = runCatching {
        val uri = Uri.withAppendedPath(ContactsContract.PhoneLookup.CONTENT_FILTER_URI, Uri.encode(number))
        contentResolver.query(uri, arrayOf(ContactsContract.PhoneLookup._ID), null, null, null)?.use { it.count > 0 } ?: false
    }.getOrDefault(false)
}
