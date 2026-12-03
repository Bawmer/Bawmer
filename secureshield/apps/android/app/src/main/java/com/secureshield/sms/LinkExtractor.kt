package com.secureshield.sms

/** Finds links in message text, including bare hosts like "bit.ly/x". Pure logic. */
object LinkExtractor {
    private val url = Regex(
        """(?i)\b((?:https?://|www\.)[^\s<>"']+|(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+(?:[a-z]{2,24})(?:/[^\s<>"']*)?)""",
    )
    private val trailing = ".,;:!?)]}'\""
    // File-like words ("report.pdf") and common abbreviations are not links.
    private val notTld = setOf("pdf", "jpg", "png", "doc", "docx", "txt", "zip", "mp3", "mp4", "eg", "ie", "etc")

    fun extract(text: String, max: Int = 10): List<String> =
        url.findAll(text).map { it.value.trimEnd { c -> c in trailing } }
            .filter { link ->
                val host = link.substringAfter("://").substringBefore('/').substringBefore('?')
                val tld = host.substringAfterLast('.').lowercase()
                link.contains("://") || link.startsWith("www.", true) || (tld !in notTld && host.count { it == '.' } >= 1)
            }
            .filter { it.length in 4..2048 }
            .distinct().take(max).toList()
}
