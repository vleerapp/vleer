package app.vleerapp.vleer.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.navigation.compose.composable
import androidx.navigation.compose.rememberNavController
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Store

@Composable
fun Setup(done: () -> Unit) {
    val navigation = rememberNavController()
    CompositionLocalProvider(
        LocalNavigation provides navigation,
        LocalBottomInset provides WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding(),
    ) {
        Box(Modifier.fillMaxSize().background(Vleer.background)) {
            PageHost(navigation, "setup") {
                composable("setup") { SetupPage(done) }
                page("setupServer") { ServerForm(null) }
            }
        }
    }
}

@Composable
private fun SetupPage(done: () -> Unit) {
    val navigation = LocalNavigation.current
    val folders = Store.live("folders", 1000, emptyList()) { scanFolders() }
    val servers = Store.live("servers", 700, emptyList()) { servers().map { it to serverState(it.id) } }
    var problem by remember { mutableStateOf<String?>(null) }
    val choose = rememberFolderPicker { problem = it }

    Page("Setup", root = true) {
        Welcome(Modifier)
        Section("Add your music") {
            LinkRow(
                R.drawable.ic_local,
                "Add music folder",
                folders.joinToString { it.path.substringAfterLast('/') }.ifEmpty { "Songs on this phone" },
            ) { choose(null) }
            Divider()
            LinkRow(
                R.drawable.ic_remote,
                "Add server",
                servers.joinToString { it.first.name }.ifEmpty { "Any OpenSubsonic server" },
            ) { navigation.open("setupServer") }
        }
        problem?.let { Note(it, Vleer.warning) }
        TelemetrySection()
        VButton(
            if (folders.isEmpty() && servers.isEmpty()) "Skip for now" else "Continue",
            null,
            Modifier.fillMaxWidth(),
            Variant.ACCENT,
            onClick = done,
        )
    }
}
