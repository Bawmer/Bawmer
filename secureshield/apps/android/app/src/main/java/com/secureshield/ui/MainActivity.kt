package com.secureshield.ui

import android.Manifest
import android.content.Intent
import android.net.VpnService
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Menu
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import com.secureshield.Prefs
import com.secureshield.vpn.ShieldVpnService

enum class Tab(val label: String, val icon: ImageVector) {
    HOME("Home", Icons.Filled.Home),
    APPS("Apps", Icons.Filled.Menu),
    NETWORK("Network", Icons.Filled.Lock),
    PROTECT("Protect", Icons.Filled.Settings),
    ACCOUNT("Account", Icons.Filled.AccountCircle),
}

class MainActivity : ComponentActivity() {
    private val vpnConsent = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        if (it.resultCode == RESULT_OK) startShield()
    }
    private val notifPerm = registerForActivityResult(ActivityResultContracts.RequestPermission()) {}

    /** Ask for VPN consent if needed, then start the shield. */
    fun requestShield() {
        val consent = VpnService.prepare(this)
        if (consent != null) vpnConsent.launch(consent) else startShield()
    }

    private fun startShield() {
        Prefs(this).shieldOn = true
        ShieldVpnService.start(this)
    }

    fun stopShield() {
        Prefs(this).shieldOn = false
        ShieldVpnService.stop(this)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (Build.VERSION.SDK_INT >= 33) notifPerm.launch(Manifest.permission.POST_NOTIFICATIONS)
        val shared = intent?.takeIf { it.action == Intent.ACTION_SEND }?.getStringExtra(Intent.EXTRA_TEXT)
        setContent {
            SsTheme {
                var tab by rememberSaveable { mutableStateOf(if (shared != null) Tab.NETWORK else Tab.HOME) }
                Scaffold(bottomBar = {
                    NavigationBar {
                        Tab.entries.forEach { t ->
                            NavigationBarItem(
                                selected = tab == t, onClick = { tab = t },
                                icon = { Icon(t.icon, contentDescription = t.label) }, label = { Text(t.label) },
                            )
                        }
                    }
                }) { pad ->
                    val m = Modifier.padding(pad)
                    when (tab) {
                        Tab.HOME -> HomeScreen(this, m)
                        Tab.APPS -> AppsScreen(this, m)
                        Tab.NETWORK -> NetworkScreen(this, m, shared)
                        Tab.PROTECT -> ProtectScreen(this, m)
                        Tab.ACCOUNT -> AccountScreen(m)
                    }
                }
            }
        }
    }
}
