package com.secureshield.ui

import android.Manifest
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.storage.StorageManager
import android.provider.Settings
import android.text.format.Formatter
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import com.secureshield.clean.Cleaner
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** "Clean phone" card on the home screen. */
@Composable
fun CleanSection(act: MainActivity) {
    val scope = rememberCoroutineScope()
    val cleaner = remember { Cleaner(act) }
    var access by remember { mutableStateOf(cleaner.hasAccess()) }
    var scan by remember { mutableStateOf<Cleaner.Scan?>(null) }
    var cache by remember { mutableStateOf(0L) }
    var busy by remember { mutableStateOf(false) }
    var result by remember { mutableStateOf<String?>(null) }
    fun size(b: Long) = Formatter.formatShortFileSize(act, b)
    fun rescan() {
        scope.launch {
            busy = true
            access = cleaner.hasAccess()
            cache = withContext(Dispatchers.IO) { cleaner.cacheBytes() }
            scan = withContext(Dispatchers.IO) { runCatching { cleaner.scan() }.getOrNull() }
            busy = false
        }
    }
    val askLegacy = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { rescan() }
    // Rescan when the user comes back from the "All files access" screen.
    val owner = LocalLifecycleOwner.current
    DisposableEffect(owner) {
        val o = LifecycleEventObserver { _, e -> if (e == Lifecycle.Event.ON_RESUME) rescan() }
        owner.lifecycle.addObserver(o)
        onDispose { owner.lifecycle.removeObserver(o) }
    }

    Section("Clean phone") {
        Text(
            "Removes leftover app installers, unfinished downloads and temp files from Download and Bluetooth, " +
                "empty folders there, thumbnail caches and SecureShield's own cache. Photos, videos, documents " +
                "and music are never touched.",
            style = MaterialTheme.typography.bodySmall,
        )
        if (!access) {
            OutlinedButton(onClick = {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    val i = Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:${act.packageName}"))
                    runCatching { act.startActivity(i) }.onFailure {
                        act.startActivity(Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION))
                    }
                } else {
                    askLegacy.launch(Manifest.permission.WRITE_EXTERNAL_STORAGE)
                }
            }) { Text("Allow file access to find junk") }
        }
        val s = scan
        if (busy) {
            Text("Looking for junk…")
        } else {
            s?.let { sc ->
                Cleaner.Kind.entries.forEach { k ->
                    val items = sc.of(k)
                    if (items.isNotEmpty()) Text("${k.label}: ${items.size} · ${size(items.sumOf { it.size })}")
                }
                if (access && sc.items.isEmpty()) Text("No junk files found.")
            }
            Text("SecureShield cache: ${size(cache)}")
            val total = (s?.bytes ?: 0L) + cache
            Row(verticalAlignment = Alignment.CenterVertically) {
                Button(enabled = total > 0 || s?.items?.isNotEmpty() == true, onClick = {
                    scope.launch {
                        busy = true
                        val (n, freed) = withContext(Dispatchers.IO) {
                            val (files, bytes) = s?.let { cleaner.deleteAll(it.items) } ?: (0 to 0L)
                            files to bytes + cleaner.clearCache()
                        }
                        result = "Freed ${size(freed)} ($n items)"
                        busy = false
                        rescan()
                    }
                }) { Text("Clean (${size(total)})") }
                TextButton(onClick = { rescan() }) { Text("Rescan") }
            }
        }
        result?.let { Text(it, color = Good) }
        OutlinedButton(onClick = {
            // Android's own cleaner for other apps' caches and unused apps.
            runCatching { act.startActivity(Intent(StorageManager.ACTION_MANAGE_STORAGE)) }.onFailure {
                act.startActivity(Intent(Settings.ACTION_INTERNAL_STORAGE_SETTINGS))
            }
        }) { Text("Free up more space (Android)") }
    }
}
