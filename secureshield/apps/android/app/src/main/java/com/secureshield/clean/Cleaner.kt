package com.secureshield.clean

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.os.Environment
import androidx.core.content.ContextCompat
import java.io.File
import java.nio.file.Files

/**
 * Phone cleaning:
 *  - SecureShield's own cache (always);
 *  - on Android 8-10 with the storage permission (opt-in): leftover app
 *    installers, unfinished
 *    downloads and temp files in Download and Bluetooth, empty folders there,
 *    and the thumbnail caches Android rebuilds on its own. Photos, videos,
 *    documents and music are never matched;
 *  - Android's own "Free up space" screen for other apps' caches, which no
 *    normal app may clear since Android 6.
 * Links are never followed; everything stays inside those folders.
 */
class Cleaner(private val ctx: Context) {

    /** A file or folder found by a scan. */
    data class Item(val file: File, val size: Long, val kind: Kind, val modified: Long = 0L)

    enum class Kind(val label: String) {
        INSTALLER("Old app installers (APK)"),
        PARTIAL("Unfinished downloads"),
        TEMP("Temporary files"),
        THUMBNAILS("Thumbnail cache"),
        EMPTY("Empty folders"),
    }

    data class Scan(val items: List<Item>) {
        val bytes: Long get() = items.sumOf { it.size }
        fun of(k: Kind) = items.filter { it.kind == k }
    }

    /** Shared-storage cleaning is possible on this Android version (8-10). */
    val canAskAccess: Boolean get() = Build.VERSION.SDK_INT < Build.VERSION_CODES.R

    /** Whether the app may read and delete files in shared storage. */
    fun hasAccess(): Boolean = canAskAccess &&
        ContextCompat.checkSelfPermission(ctx, Manifest.permission.WRITE_EXTERNAL_STORAGE) ==
        PackageManager.PERMISSION_GRANTED

    private fun caches() = listOfNotNull(ctx.cacheDir, ctx.codeCacheDir, ctx.externalCacheDir)

    fun cacheBytes(): Long = caches().sumOf(::size)

    fun clearCache(): Long {
        val before = cacheBytes()
        caches().forEach { d -> d.listFiles()?.forEach { it.deleteRecursively() } }
        return (before - cacheBytes()).coerceAtLeast(0)
    }

    /** Scan shared storage (needs [hasAccess]). */
    fun scan(now: Long = System.currentTimeMillis()): Scan {
        if (!hasAccess()) return Scan(emptyList())
        val root = Environment.getExternalStorageDirectory()
        val out = mutableListOf<Item>()
        for (d in listOf(Environment.DIRECTORY_DOWNLOADS, "Bluetooth")) {
            val dir = File(root, d)
            if (isDir(dir)) walk(dir, 0, now, out)
        }
        for (d in listOf("DCIM/.thumbnails", "Pictures/.thumbnails", "Movies/.thumbnails")) {
            val dir = File(root, d)
            if (isDir(dir)) {
                dir.listFiles()?.filter { isFile(it) }?.forEach {
                    out += Item(it, it.length(), Kind.THUMBNAILS, it.lastModified())
                }
            }
        }
        return Scan(out)
    }

    /** Returns true when everything in `dir` is junk (so `dir` empties out). */
    private fun walk(dir: File, depth: Int, now: Long, out: MutableList<Item>): Boolean {
        val children = dir.listFiles() ?: return false
        var removable = 0
        for (f in children) {
            if (isDir(f)) {
                // Hidden folders belong to other apps: left alone.
                if (depth < 6 && !f.name.startsWith(".") && walk(f, depth + 1, now, out)) {
                    out += Item(f, 0, Kind.EMPTY)
                    removable++
                }
            } else if (isFile(f)) {
                val m = f.lastModified()
                classify(f.name, m, now)?.let { out += Item(f, f.length(), it, m); removable++ }
            }
        }
        return depth > 0 && removable == children.size
    }

    fun deleteAll(items: List<Item>): Pair<Int, Long> {
        var n = 0
        var bytes = 0L
        // Files first, then folders deepest first (the scan lists them so).
        for (i in items.sortedBy { it.kind == Kind.EMPTY }) {
            val ok = if (i.kind == Kind.EMPTY) isDir(i.file) && (i.file.listFiles()?.isEmpty() == true) && i.file.delete()
            // Re-checked right before deleting: a file replaced since the scan
            // (a new download with the same name) is kept.
            else isFile(i.file) && i.file.length() == i.size && i.file.lastModified() == i.modified &&
                i.file.delete()
            if (ok) { n++; bytes += i.size }
        }
        return n to bytes
    }

    companion object {
        private const val DAY = 86_400_000L

        private fun isDir(f: File) = f.isDirectory && !Files.isSymbolicLink(f.toPath())
        private fun isFile(f: File) = f.isFile && !Files.isSymbolicLink(f.toPath())

        /** Rule for one file in Download/Bluetooth (pure, unit-testable). */
        fun classify(name: String, modified: Long, now: Long): Kind? {
            val n = name.lowercase()
            if (now - modified <= DAY) return null // a download or install may still be running
            return when {
                n.endsWith(".apk") || n.endsWith(".apks") || n.endsWith(".xapk") -> Kind.INSTALLER
                n.endsWith(".crdownload") || n.endsWith(".part") || n.endsWith(".partial") ||
                    n.endsWith(".download") -> Kind.PARTIAL
                n.endsWith(".tmp") || n.endsWith(".temp") || n == "thumbs.db" || n == ".ds_store" -> Kind.TEMP
                else -> null
            }
        }

        private fun size(f: File): Long =
            if (isDir(f)) f.listFiles()?.sumOf(::size) ?: 0L else f.length()
    }
}
