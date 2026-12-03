package com.secureshield.call

/**
 * Call filter decisions (master spec §3.9). Numbers are normalised to digits
 * with a leading '+' kept. Pure logic; unit-tested.
 */
object CallRules {
    enum class Action { ALLOW, SILENCE, REJECT }

    data class Settings(
        val enabled: Boolean = true,
        val blockHidden: Boolean = false,
        val blocked: Set<String> = emptySet(),
        val blockedPrefixes: Set<String> = emptySet(),
        val silenceUnknown: Boolean = false,
    )

    fun normalise(n: String): String {
        val t = n.trim()
        val digits = t.filter(Char::isDigit)
        return if (t.startsWith("+")) "+$digits" else if (t.startsWith("00")) "+${digits.drop(2)}" else digits
    }

    /**
     * @param number the caller, or null/blank if hidden
     * @param inContacts the caller is a saved contact (always allowed)
     */
    fun decide(number: String?, inContacts: Boolean, s: Settings): Action {
        if (!s.enabled || inContacts) return Action.ALLOW
        if (number.isNullOrBlank()) return if (s.blockHidden) Action.REJECT else Action.ALLOW
        val n = normalise(number)
        if (s.blocked.any { normalise(it) == n }) return Action.REJECT
        if (s.blockedPrefixes.any { p -> normalise(p).let { it.isNotEmpty() && n.startsWith(it) } }) return Action.REJECT
        return if (s.silenceUnknown) Action.SILENCE else Action.ALLOW
    }
}
