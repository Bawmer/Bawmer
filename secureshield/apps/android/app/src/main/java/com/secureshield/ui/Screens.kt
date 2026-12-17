package com.secureshield.ui

import android.Manifest
import android.app.admin.DevicePolicyManager
import android.app.role.RoleManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationManagerCompat
import com.secureshield.Prefs
import com.secureshield.antitheft.AdminReceiver
import com.secureshield.core.Core
import com.secureshield.net.WifiCheck
import com.secureshield.net.WifiReader
import com.secureshield.scan.AppReport
import com.secureshield.scan.AppScanner
import com.secureshield.scan.PermissionRisk
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** Last full scan, kept for the Apps tab during this process. */
object ScanState {
    var reports by mutableStateOf<List<AppReport>>(emptyList())
    var progress by mutableStateOf<Pair<Int, Int>?>(null)
}

private fun levelColor(l: String) = when (l) {
    "malicious" -> Bad
    "suspicious", "pup" -> Warn
    "clean" -> Good
    else -> Color.Gray
}

private fun riskColor(l: PermissionRisk.Level) = when (l) {
    PermissionRisk.Level.HIGH -> Bad
    PermissionRisk.Level.MEDIUM -> Warn
    PermissionRisk.Level.LOW -> Good
}

@Composable
private fun Screen(modifier: Modifier, content: @Composable () -> Unit) {
    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(vertical = 8.dp)) { content() }
}

@Composable
fun HomeScreen(act: MainActivity, modifier: Modifier) {
    val scope = rememberCoroutineScope()
    var status by remember { mutableStateOf<JSONObject?>(null) }
    var shield by remember { mutableStateOf(Prefs(act).shieldOn) }
    var docResult by remember { mutableStateOf<String?>(null) }
    val pickDoc = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri: Uri? ->
        if (uri != null) scope.launch {
            val r = withContext(Dispatchers.IO) { AppScanner(act).scanDocument(uri, uri.lastPathSegment ?: "file") }
            docResult = r?.let { if (it.optBoolean("threat")) "Threat: ${it.optString("detection")}" else "No threat found" } ?: "Could not read the file"
        }
    }
    var updating by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { status = withContext(Dispatchers.IO) { Core.status().obj() } }
    val threats = ScanState.reports.count { it.threat }
    Screen(modifier) {
        Section("Protection") {
            val ok = shield && threats == 0
            Text(
                if (ok) "You're protected" else if (threats > 0) "$threats threat(s) need attention" else "Web shield is off",
                style = MaterialTheme.typography.headlineSmall, color = if (ok) Good else Bad, fontWeight = FontWeight.Bold,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Web shield (blocks phishing & malware sites)", Modifier.weight(1f))
                Switch(checked = shield, onCheckedChange = {
                    shield = it
                    if (it) act.requestShield() else act.stopShield()
                })
            }
            status?.let {
                Text(
                    "Signatures v${it.opt("signatures") ?: "–"} · ${it.optInt("rules")} rules · plan ${it.optString("tier")}",
                    style = MaterialTheme.typography.bodySmall,
                )
                val u = it.optJSONObject("updates")
                val failed = u != null && !u.isNull("last_error") && u.optString("last_error").isNotEmpty()
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        definitionsLine(u, updating),
                        Modifier.weight(1f),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (failed) Bad else Color.Unspecified,
                    )
                    TextButton(enabled = !updating, onClick = {
                        updating = true
                        scope.launch {
                            withContext(Dispatchers.IO) { Core.updateDefinitions() }
                            status = withContext(Dispatchers.IO) { Core.status().obj() }
                            updating = false
                        }
                    }) { Text("Update now") }
                }
            } ?: Text(if (Core.openError != null) "Core error: ${Core.openError}" else "Starting…", style = MaterialTheme.typography.bodySmall)
        }
        Section("Scan") {
            val p = ScanState.progress
            if (p != null) {
                LinearProgressIndicator(progress = { p.first / p.second.coerceAtLeast(1).toFloat() }, modifier = Modifier.fillMaxWidth())
                Text("Scanning app ${p.first} of ${p.second}")
            } else {
                Button(onClick = {
                    scope.launch {
                        ScanState.progress = 0 to 1
                        ScanState.reports = withContext(Dispatchers.IO) {
                            AppScanner(act).scanAll { i, n -> ScanState.progress = i to n }
                        }
                        ScanState.progress = null
                    }
                }) { Text("Scan installed apps") }
                if (ScanState.reports.isNotEmpty()) Text("${ScanState.reports.size} apps scanned, $threats threat(s), ${ScanState.reports.count { it.risk.level == PermissionRisk.Level.HIGH }} high-risk")
            }
            OutlinedButton(onClick = { pickDoc.launch(arrayOf("*/*")) }) { Text("Scan a file…") }
            docResult?.let { Text(it) }
        }
        CleanSection(act)
    }
}

@Composable
fun AppsScreen(act: MainActivity, modifier: Modifier) {
    val list = ScanState.reports
    if (list.isEmpty()) {
        Screen(modifier) { Section("Apps") { Text("Run a scan on the Home tab to see every app's verdict and permission risk.") } }
        return
    }
    LazyColumn(modifier.fillMaxSize()) {
        items(list, key = { it.pkg }) { r ->
            Section(r.label) {
                Text(r.pkg, style = MaterialTheme.typography.bodySmall)
                Text(
                    if (r.threat) "${r.level.uppercase()}: ${r.detection ?: ""}" else "No malware found",
                    color = levelColor(r.level), fontWeight = FontWeight.SemiBold,
                )
                Text("Permission risk: ${r.risk.level.name.lowercase()} (${r.risk.score})", color = riskColor(r.risk.level))
                r.risk.reasons.take(4).forEach { Text("• $it", style = MaterialTheme.typography.bodySmall) }
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (!r.system) OutlinedButton(onClick = {
                        act.startActivity(Intent(Intent.ACTION_DELETE, Uri.parse("package:${r.pkg}")))
                    }) { Text("Uninstall") }
                    TextButton(onClick = {
                        act.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${r.pkg}")))
                    }) { Text("Permissions") }
                }
            }
        }
    }
}

@Composable
fun NetworkScreen(act: MainActivity, modifier: Modifier, shared: String?) {
    val scope = rememberCoroutineScope()
    val prefs = remember { Prefs(act) }
    var mode by remember { mutableStateOf(prefs.vpnMode) }
    var gateway by remember { mutableStateOf(prefs.gateway) }
    var gateways by remember { mutableStateOf<List<JSONObject>>(emptyList()) }
    var china by remember { mutableStateOf(false) }
    var vpn by remember { mutableStateOf<JSONObject?>(null) }
    var wifi by remember { mutableStateOf<WifiReader.Result?>(null) }
    var url by remember { mutableStateOf(shared ?: "") }
    var urlVerdict by remember { mutableStateOf<JSONObject?>(null) }
    val locPerm = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        wifi = WifiReader.read(act)
    }
    LaunchedEffect(Unit) {
        gateways = withContext(Dispatchers.IO) {
            Core.vpnGateways().arr()?.let { a -> (0 until a.length()).map { a.getJSONObject(it) } } ?: emptyList()
        }
        china = withContext(Dispatchers.IO) { Core.vpnChinaMode().value as? Boolean ?: false }
        wifi = WifiReader.read(act)
        if (shared != null) urlVerdict = withContext(Dispatchers.IO) { Core.checkUrl(shared).obj() }
        while (true) {
            vpn = withContext(Dispatchers.IO) { Core.vpnStatus().obj() }
            delay(2000)
        }
    }
    fun apply() {
        prefs.vpnMode = mode
        prefs.gateway = gateway
        if (prefs.shieldOn) act.requestShield()
    }
    Screen(modifier) {
        Section("Secure VPN") {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(selected = mode == "dns", onClick = { mode = "dns"; apply() }, label = { Text("Web shield only") })
                FilterChip(selected = mode == "wireguard", onClick = { mode = "wireguard"; apply() }, label = { Text("VPN") })
            }
            if (mode == "wireguard") {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f)) {
                        Text("China mode (stealth)")
                        Text(
                            "Looks like normal HTTPS on port 443 and picks Hong Kong, Taiwan, Japan … automatically. Everything goes through the VPN.",
                            style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Switch(checked = china, onCheckedChange = { on ->
                        china = on
                        scope.launch {
                            gateways = withContext(Dispatchers.IO) {
                                Core.vpnSetChinaMode(on)
                                Core.vpnGateways().arr()?.let { a -> (0 until a.length()).map { a.getJSONObject(it) } } ?: emptyList()
                            }
                            gateway = null
                            apply()
                        }
                    })
                }
                gateways.forEach { g ->
                    val id = g.optString("id")
                    val avail = g.optBoolean("available")
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            "${g.optString("name")}${if (g.optBoolean("auto")) " (automatic)" else ""}" +
                                (if (g.optBoolean("stealth")) " · China mode" else "") +
                                (if (!avail) (if (china && !g.optBoolean("stealth")) " – no China mode" else " – Premium") else ""),
                            Modifier.weight(1f), color = if (avail) Color.Unspecified else Color.Gray,
                        )
                        FilterChip(selected = gateway == id,
                            enabled = avail, onClick = { gateway = id; apply() }, label = { Text("Use") })
                    }
                }
                TextButton(onClick = { gateway = null; apply() }) { Text("Automatic location") }
            }
            val v = vpn
            if (v?.optBoolean("running") == true) {
                val plan = v.optJSONObject("plan")
                Text(
                    if (plan?.optString("mode") == "wireguard") "Connected: ${plan.optString("gateway_name")} · ↓${bytes(v.optLong("rx"))} ↑${bytes(v.optLong("tx"))}"
                    else "Web shield active", color = Good,
                )
                Text("DNS: ${v.optLong("dns_queries")} lookups, ${v.optLong("dns_blocked")} blocked", style = MaterialTheme.typography.bodySmall)
                v.optString("error").takeIf { it.isNotEmpty() && it != "null" }?.let { Text("Problem: $it", color = Bad) }
                val recent = v.optJSONArray("recent_blocked")
                if (recent != null) for (i in (recent.length() - 1 downTo maxOf(0, recent.length() - 5))) {
                    val b = recent.getJSONObject(i)
                    Text("Blocked ${b.optString("name")}: ${b.optString("reason")}", style = MaterialTheme.typography.bodySmall, color = Bad)
                }
            } else Text("Off – turn on the web shield on the Home tab.")
            Text("Kill switch: in Android Settings › VPN › SecureShield, turn on Always-on VPN and Block connections without VPN.", style = MaterialTheme.typography.bodySmall)
        }
        Section("Wi-Fi security") {
            val w = wifi
            when {
                w == null -> Text("Checking…")
                !w.connected -> Text("Not connected to Wi-Fi.")
                else -> {
                    val sev = WifiCheck.overall(w.findings)
                    Text(w.network?.ssid ?: "", fontWeight = FontWeight.SemiBold)
                    w.findings.forEach { f ->
                        Text("${f.title}: ${f.detail}", color = when (f.severity) {
                            WifiCheck.Severity.DANGER -> Bad
                            WifiCheck.Severity.WARN -> Warn
                            WifiCheck.Severity.OK -> Good
                        })
                    }
                    if (sev != WifiCheck.Severity.OK && mode != "wireguard") Button(onClick = { mode = "wireguard"; apply(); act.requestShield() }) { Text("Turn on VPN") }
                }
            }
            TextButton(onClick = { locPerm.launch(Manifest.permission.ACCESS_FINE_LOCATION) }) { Text("Check for fake access points (needs location)") }
        }
        Section("Check a link") {
            OutlinedTextField(url, { url = it }, label = { Text("Web address") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri))
            Button(onClick = { scope.launch { urlVerdict = withContext(Dispatchers.IO) { Core.checkUrl(url).obj() } } }) { Text("Check") }
            urlVerdict?.let {
                val a = it.optString("action")
                Text(
                    when (a) { "block" -> "Dangerous: "; "warn" -> "Be careful: "; "allow" -> "Looks safe: "; else -> "" } + it.optString("reason", it.optString("error")),
                    color = when (a) { "block" -> Bad; "warn" -> Warn; else -> Good },
                )
            }
        }
    }
}

private fun listenerEnabled(ctx: Context) = NotificationManagerCompat.getEnabledListenerPackages(ctx).contains(ctx.packageName)

@Composable
fun ProtectScreen(act: MainActivity, modifier: Modifier) {
    val prefs = remember { Prefs(act) }
    var tick by remember { mutableStateOf(0) }
    val refresh = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { tick++ }
    val perms = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { tick++ }
    var blocked by remember { mutableStateOf(prefs.calls.blocked.joinToString(", ")) }
    val dpm = act.getSystemService(DevicePolicyManager::class.java)
    Screen(modifier) {
        key(tick) {
            Section("Messages") {
                Text("Warns about dangerous links in texts and chat apps. Messages are checked on this phone.")
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Link check", Modifier.weight(1f))
                    Switch(prefs.smsCheck, { prefs.smsCheck = it; tick++ })
                }
                if (!listenerEnabled(act)) Button(onClick = {
                    refresh.launch(Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS))
                }) { Text("Allow notification access") } else Text("Notification access granted", color = Good)
            }
            Section("Calls") {
                if (Build.VERSION.SDK_INT >= 29) {
                    val rm = act.getSystemService(RoleManager::class.java)
                    val held = rm.isRoleHeld(RoleManager.ROLE_CALL_SCREENING)
                    if (!held) Button(onClick = { refresh.launch(rm.createRequestRoleIntent(RoleManager.ROLE_CALL_SCREENING)) }) { Text("Turn on call filter") }
                    else Text("Call filter on", color = Good)
                } else Text("The call filter needs Android 10 or later.")
                val c = prefs.calls
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Block hidden numbers", Modifier.weight(1f))
                    Switch(c.blockHidden, { prefs.calls = c.copy(blockHidden = it); tick++ })
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Silence callers not in contacts", Modifier.weight(1f))
                    Switch(c.silenceUnknown, {
                        prefs.calls = c.copy(silenceUnknown = it); tick++
                        if (it) perms.launch(arrayOf(Manifest.permission.READ_CONTACTS))
                    })
                }
                OutlinedTextField(blocked, { blocked = it }, label = { Text("Blocked numbers or prefixes (+44…)") }, modifier = Modifier.fillMaxWidth())
                TextButton(onClick = {
                    val all = blocked.split(',', ' ', '\n').map { it.trim() }.filter { it.isNotEmpty() }
                    prefs.calls = c.copy(blocked = all.filter { !it.endsWith("*") }.toSet(), blockedPrefixes = all.filter { it.endsWith("*") }.map { it.trimEnd('*') }.toSet())
                    tick++
                }) { Text("Save (end a prefix with *)") }
            }
            Section("Anti-theft") {
                Text("Lock, locate, sound an alarm on or erase this phone from the SecureShield web console (sign in on the Account tab). Commands are signed with a key only your password can make.")
                val admin = dpm.isAdminActive(AdminReceiver.component(act))
                if (!admin) Button(onClick = {
                    refresh.launch(Intent(DevicePolicyManager.ACTION_ADD_DEVICE_ADMIN)
                        .putExtra(DevicePolicyManager.EXTRA_DEVICE_ADMIN, AdminReceiver.component(act))
                        .putExtra(DevicePolicyManager.EXTRA_ADD_EXPLANATION, "Needed to lock or erase this phone remotely."))
                }) { Text("Allow remote lock & erase") } else Text("Remote lock & erase allowed", color = Good)
                OutlinedButton(onClick = {
                    perms.launch(arrayOf(Manifest.permission.ACCESS_FINE_LOCATION, Manifest.permission.ACCESS_COARSE_LOCATION))
                }) { Text("Allow locating this phone") }
                if (Build.VERSION.SDK_INT >= 29) TextButton(onClick = {
                    perms.launch(arrayOf(Manifest.permission.ACCESS_BACKGROUND_LOCATION))
                }) { Text("Allow location while closed (needed for remote locate)") }
                Text("The phone checks for commands about every 15 minutes.", style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}

@Composable
private fun key(k: Int, content: @Composable () -> Unit) = androidx.compose.runtime.key(k) { content() }

@Composable
fun AccountScreen(modifier: Modifier) {
    val scope = rememberCoroutineScope()
    var info by remember { mutableStateOf<JSONObject?>(null) }
    var msg by remember { mutableStateOf<String?>(null) }
    var email by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var totp by remember { mutableStateOf("") }
    var server by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    val ctx = androidx.compose.ui.platform.LocalContext.current
    fun act(a: JSONObject) {
        busy = true
        scope.launch {
            val r = withContext(Dispatchers.IO) { Core.account(a) }
            val o = r.obj()
            info = o?.optJSONObject("account") ?: info
            msg = if (o?.optBoolean("ok") == false) o.optString("message") else null
            if (!r.ok) msg = r.error
            password = ""
            busy = false
        }
    }
    LaunchedEffect(Unit) { act(JSONObject().put("action", "status")) }
    Screen(modifier) {
        val i = info
        if (i?.optBoolean("signed_in") == true) {
            Section("Account") {
                Text(i.optString("email"), fontWeight = FontWeight.SemiBold)
                Text("Plan: ${i.optString("plan")} (${i.optString("tier")})")
                if (i.optBoolean("trial_available")) Button(onClick = { act(JSONObject().put("action", "start_trial")) }, enabled = !busy) { Text("Start 30-day Premium trial") }
                val devs = i.optJSONArray("devices")
                Text("Devices (${devs?.length() ?: 0}/${i.optInt("device_limit")})")
                if (devs != null) for (d in 0 until devs.length()) {
                    val dv = devs.getJSONObject(d)
                    Text("• ${dv.optString("name")} (${dv.optString("platform")})${if (dv.optBoolean("current")) " – this phone" else ""}", style = MaterialTheme.typography.bodySmall)
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Cloud reputation lookups", Modifier.weight(1f))
                    Switch(i.optBoolean("cloud"), { act(JSONObject().put("action", "cloud").put("on", it)) })
                }
                OutlinedButton(onClick = { act(JSONObject().put("action", "sign_out")) }, enabled = !busy) { Text("Sign out") }
                if (!deleting) {
                    TextButton(onClick = { deleting = true }, enabled = !busy) { Text("Delete account…", color = Bad) }
                } else {
                    Text("Deleting the account removes your devices, licence, synced settings and anti-theft data from the server for good. Cancel a renewing subscription first.", style = MaterialTheme.typography.bodySmall)
                    OutlinedTextField(password, { password = it }, label = { Text("Password to confirm") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                        visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password))
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Button(onClick = { deleting = false; act(JSONObject().put("action", "delete_account").put("password", password)) },
                            enabled = !busy && password.isNotEmpty(), colors = ButtonDefaults.buttonColors(containerColor = Bad)) { Text("Delete for good") }
                        OutlinedButton(onClick = { deleting = false; password = "" }) { Text("Cancel") }
                    }
                }
            }
        } else {
            Section("Sign in") {
                if (i?.isNull("server") != false) {
                    OutlinedTextField(server, { server = it }, label = { Text("Account server (https://…)") }, singleLine = true, modifier = Modifier.fillMaxWidth())
                    TextButton(onClick = {
                        scope.launch {
                            val r = withContext(Dispatchers.IO) { Core.call("setServer", JSONObject().put("url", server)) }
                            msg = if (r.ok) null else r.error
                            act(JSONObject().put("action", "status"))
                        }
                    }) { Text("Save server") }
                }
                OutlinedTextField(email, { email = it }, label = { Text("E-mail") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Email))
                OutlinedTextField(password, { password = it }, label = { Text("Password") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    visualTransformation = PasswordVisualTransformation(), keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password))
                OutlinedTextField(totp, { totp = it }, label = { Text("Two-factor code (if on)") }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
                Text("Your password never leaves this phone; only a derived key is sent.", style = MaterialTheme.typography.bodySmall)
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    fun signIn(register: Boolean) = act(
                        JSONObject().put("action", "sign_in").put("email", email.trim()).put("password", password)
                            .put("register", register).apply { if (totp.isNotBlank()) put("totp", totp.trim()) },
                    )
                    Button(onClick = { signIn(false) }, enabled = !busy && email.isNotBlank() && password.isNotEmpty()) { Text("Sign in") }
                    OutlinedButton(onClick = { signIn(true) }, enabled = !busy && email.isNotBlank() && password.length >= 10) { Text("Create account") }
                }
            }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth().padding(16.dp))
        msg?.let { Text(it, color = Bad, modifier = Modifier.padding(16.dp)) }
        Spacer(Modifier.height(24.dp))
        // Privacy policy: served by the account server at /privacy (docs/privacy-policy.md).
        val policyServer = i?.optString("server")?.takeIf { it.startsWith("https://") }
        if (policyServer != null) TextButton(onClick = {
            runCatching { ctx.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(policyServer.trimEnd('/') + "/privacy"))) }
        }, modifier = Modifier.padding(horizontal = 8.dp)) { Text("Privacy policy") }
        Text("SecureShield ${runCatching { com.secureshield.core.NativeCore.version() }.getOrDefault("")}", style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(16.dp))
    }
}

/** "Virus definitions: updated 12 min ago · checked automatically every hour". */
private fun definitionsLine(u: org.json.JSONObject?, updating: Boolean): String {
    if (updating) return "Checking for new virus definitions…"
    val ok = u?.optLong("last_success", 0L) ?: 0L
    val err = u?.takeUnless { it.isNull("last_error") }?.optString("last_error")
    val ago = if (ok > 0) {
        val m = ((System.currentTimeMillis() / 1000 - ok) / 60).coerceAtLeast(0)
        when {
            m < 1 -> "just now"
            m < 60 -> "$m min ago"
            m < 48 * 60 -> "${m / 60} h ago"
            else -> "${m / 1440} days ago"
        }
    } else null
    return when {
        !err.isNullOrEmpty() && ago != null -> "Definitions checked $ago · last try failed, retrying automatically"
        !err.isNullOrEmpty() -> "Definition update failed, retrying automatically"
        ago != null -> "Definitions up to date (checked $ago) · updated automatically every hour"
        else -> "Definitions update automatically every hour"
    }
}
