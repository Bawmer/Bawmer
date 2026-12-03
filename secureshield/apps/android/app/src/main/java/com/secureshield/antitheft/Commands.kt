package com.secureshield.antitheft

import org.json.JSONObject

/**
 * Anti-theft commands as verified by the core (MAC with the account's sync
 * key, fresh, not replayed). Parsing is pure logic; the effects live in
 * [AntiTheftWorker].
 */
data class Command(val id: Long, val kind: Kind, val message: String) {
    enum class Kind { LOCK, LOCATE, SIREN, WIPE }

    companion object {
        fun parse(o: JSONObject): Command? {
            val kind = when (o.optString("kind")) {
                "lock" -> Kind.LOCK
                "locate" -> Kind.LOCATE
                "siren" -> Kind.SIREN
                "wipe" -> Kind.WIPE
                else -> return null
            }
            val id = o.optLong("id", -1)
            if (id < 0) return null
            return Command(id, kind, o.optString("message").take(200))
        }
    }
}
