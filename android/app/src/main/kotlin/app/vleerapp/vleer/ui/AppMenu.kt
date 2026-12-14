package app.vleerapp.vleer.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import java.io.File

@Composable
fun AppMenu() {
    val navigation = LocalNavigation.current
    var open by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    val choose = rememberFolderPicker { problem = it }

    fun go(vararg parts: String) {
        open = false
        navigation.open(*parts)
    }

    Box {
        CircleButton(R.drawable.ic_account, width = 44.dp, modifier = Modifier.size(44.dp)) { open = true }
        DropdownMenu(open, { open = false }, Modifier.flush().width(300.dp), containerColor = Vleer.element) {
            val folders = Store.live("folders", 1000, emptyList()) { scanFolders() }
            val servers = Store.live("servers", 700, emptyList()) { servers().map { it to serverState(it.id) } }
            val messages = Store.live("status", 700, emptyList()) { statusMessages() }

            Header("Music Folders")
            folders.forEach { folder ->
                val available = File(folder.path).canRead()
                val missing = folder.missing.toInt()
                Entry(
                    folder.path.substringAfterLast('/'),
                    R.drawable.ic_local,
                    detail = when {
                        !available -> "This folder cannot be opened"
                        missing > 0 -> "${count(missing, "song")} missing"
                        else -> null
                    },
                    color = if (available) Vleer.text else Vleer.warning,
                    trailing = {
                        IconButton({
                            Engine.perform { removeScanFolder(folder.path) }
                            Store.reload("folders")
                        }) { VIcon(R.drawable.ic_x, Vleer.textSecondary) }
                    },
                ) { go("settings", "general") }
            }
            Entry("Add folder", R.drawable.ic_plus) { choose(null) }
            problem?.let { Column(Modifier.padding(horizontal = Vleer.gap, vertical = 4.dp)) { Note(it, Vleer.warning) } }
            Separator()

            Header("Servers")
            servers.forEach { (server, state) ->
                val failed = state?.failed == true
                Entry(
                    server.name,
                    if (failed) R.drawable.ic_warning else R.drawable.ic_remote,
                    detail = state?.detail ?: server.url,
                    color = if (failed) Vleer.warning else Vleer.text,
                    trailing = {
                        IconButton({ Engine.perform { syncServer(server.id) } }) {
                            VIcon(R.drawable.ic_download, Vleer.textSecondary)
                        }
                    },
                ) { go("server", server.id) }
            }
            Entry("Add server", R.drawable.ic_plus) { go("addServer") }
            Separator()

            Entry("Refresh Library", R.drawable.ic_replay) {
                Engine.perform {
                    rescan()
                    syncAll()
                }
            }
            messages.forEach { message ->
                Column(Modifier.padding(horizontal = Vleer.gap, vertical = 4.dp)) {
                    Note(message.text, if (message.warning) Vleer.warning else Vleer.textSecondary)
                    message.ratio?.let { ratio ->
                        LinearProgressIndicator({ ratio }, color = Vleer.accent, trackColor = Vleer.elementHover)
                    }
                }
            }
            Separator()
            Entry("Settings", R.drawable.ic_settings) { go("settings") }
        }
    }
}

@Composable
private fun Header(title: String) {
    Text(
        title,
        Modifier.padding(start = Vleer.gap, end = Vleer.gap, top = 12.dp, bottom = 4.dp),
        color = Vleer.textSecondary,
        style = Type.subtext,
    )
}

@Composable
private fun Separator() {
    HorizontalDivider(color = Vleer.elementHover)
}

@Composable
private fun Entry(
    title: String,
    icon: Int,
    detail: String? = null,
    color: Color = Vleer.text,
    trailing: (@Composable () -> Unit)? = null,
    onClick: () -> Unit,
) {
    DropdownMenuItem(
        text = {
            Column {
                Text(title, color = color, style = Type.body, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (detail != null) {
                    Text(
                        detail,
                        color = Vleer.textSecondary,
                        style = Type.subtext,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        },
        leadingIcon = { VIcon(icon, color) },
        trailingIcon = trailing,
        onClick = onClick,
    )
}
