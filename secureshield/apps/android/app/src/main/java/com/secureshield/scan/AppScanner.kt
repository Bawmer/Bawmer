package com.secureshield.scan

import android.content.Context
import android.content.pm.ApplicationInfo
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import com.secureshield.core.Core
import org.json.JSONObject

/** One installed app after the scan. */
data class AppReport(
    val pkg: String,
    val label: String,
    val system: Boolean,
    val installer: String?,
    val risk: PermissionRisk.Assessment,
    val level: String,        // engine level: clean, suspicious, malicious, ...
    val detection: String?,
    val sha256: String?,
) {
    val threat: Boolean get() = level == "malicious" || level == "suspicious" || level == "pup"
}

/**
 * Installed-app scanner (master spec §3.9): every APK through the shared
 * engine (signatures, YARA, heuristics), then one batched cloud lookup, plus
 * a permission risk score.
 */
class AppScanner(private val ctx: Context) {
    private val pm = ctx.packageManager

    private fun info(pkg: String): PackageInfo? = runCatching {
        val flags = PackageManager.GET_PERMISSIONS or PackageManager.GET_SERVICES
        if (Build.VERSION.SDK_INT >= 33) pm.getPackageInfo(pkg, PackageManager.PackageInfoFlags.of(flags.toLong()))
        else @Suppress("DEPRECATION") pm.getPackageInfo(pkg, flags)
    }.getOrNull()

    private fun installer(pkg: String): String? = runCatching {
        if (Build.VERSION.SDK_INT >= 30) pm.getInstallSourceInfo(pkg).installingPackageName
        else @Suppress("DEPRECATION") pm.getInstallerPackageName(pkg)
    }.getOrNull()

    /** Granted permissions plus the privileged services the app declares. */
    private fun capabilities(pi: PackageInfo): List<String> {
        val out = mutableListOf<String>()
        val req = pi.requestedPermissions ?: emptyArray()
        val flags = pi.requestedPermissionsFlags ?: IntArray(0)
        for (i in req.indices) {
            if (i < flags.size && flags[i] and PackageInfo.REQUESTED_PERMISSION_GRANTED != 0) out += req[i]
            else if (req[i] == "android.permission.SYSTEM_ALERT_WINDOW" || req[i] == "android.permission.REQUEST_INSTALL_PACKAGES") out += req[i]
        }
        pi.services?.forEach { s: ServiceInfo -> s.permission?.let { if (it.startsWith("android.permission.BIND_")) out += it } }
        return out
    }

    fun scan(pkg: String, cloud: Boolean = true): AppReport? {
        val pi = info(pkg) ?: return null
        val ai = pi.applicationInfo ?: return null
        val system = ai.flags and ApplicationInfo.FLAG_SYSTEM != 0
        val inst = installer(pkg)
        val risk = PermissionRisk.assess(capabilities(pi), system, inst in PermissionRisk.stores)
        // APKs are world-readable: the engine reads the file directly.
        val r = Core.scanPath(ai.sourceDir, pkg).obj()
        var level = r?.optString("level") ?: "unknown"
        var detection = r?.optString("detection")?.ifEmpty { null }
        val sha = r?.optString("sha256")?.ifEmpty { null }
        if (cloud && sha != null && level == "clean") {
            Core.cloudLookup(listOf(sha)).obj()?.optJSONArray("results")?.optJSONObject(0)?.let {
                level = it.optString("level", level)
                detection = it.optString("name")
            }
        }
        return AppReport(pkg, ai.loadLabel(pm).toString(), system, inst, risk, level, detection, sha)
    }

    /** Full sweep. Engine per app, then one cloud query for all clean hashes. */
    fun scanAll(progress: (Int, Int) -> Unit = { _, _ -> }): List<AppReport> {
        val pkgs = if (Build.VERSION.SDK_INT >= 33) pm.getInstalledPackages(PackageManager.PackageInfoFlags.of(0))
        else @Suppress("DEPRECATION") pm.getInstalledPackages(0)
        val names = pkgs.map { it.packageName }.filter { it != ctx.packageName }
        val reports = names.mapIndexedNotNull { i, p -> progress(i + 1, names.size); scan(p, cloud = false) }.toMutableList()
        val clean = reports.filter { it.level == "clean" && it.sha256 != null }
        clean.chunked(200).forEach { chunk ->
            val res = Core.cloudLookup(chunk.mapNotNull { it.sha256 }).obj()?.optJSONArray("results") ?: return@forEach
            val bySha = (0 until res.length()).map { res.getJSONObject(it) }.associateBy { it.optString("sha256") }
            reports.replaceAll { r -> bySha[r.sha256]?.let { r.copy(level = it.optString("level"), detection = it.optString("name")) } ?: r }
        }
        return reports.sortedWith(compareByDescending<AppReport> { it.threat }.thenByDescending { it.risk.score })
    }

    /** Scan a user-picked document (SAF) through its descriptor path. */
    fun scanDocument(uri: android.net.Uri, name: String): JSONObject? =
        ctx.contentResolver.openFileDescriptor(uri, "r")?.use { pfd ->
            Core.scanPath("/proc/self/fd/${pfd.fd}", name).obj()
        }
}
