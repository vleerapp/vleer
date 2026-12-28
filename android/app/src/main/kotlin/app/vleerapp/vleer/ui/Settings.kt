package app.vleerapp.vleer.ui

import android.Manifest
import android.content.pm.PackageManager
import android.os.Build
import android.os.Environment
import android.provider.DocumentsContract
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Slider
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import app.vleerapp.vleer.playback.Bands
import app.vleerapp.vleer.playback.Equalizer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.ConnectState
import uniffi.vleer_ffi.IntegrationsInfo
import uniffi.vleer_ffi.MissingFile
import uniffi.vleer_ffi.QualityInfo
import uniffi.vleer_ffi.QualityKind
import uniffi.vleer_ffi.ServerDraft
import uniffi.vleer_ffi.VleerException
import uniffi.vleer_ffi.aboutInfo
import java.io.File
import java.util.Locale
import kotlin.math.roundToInt

private fun errorText(error: Throwable) =
    (error as? VleerException.Failed)?.message ?: error.message ?: "Something went wrong"

@Composable
fun Page(title: String, root: Boolean = false, content: @Composable ColumnScope.() -> Unit) {
    val scroll = rememberScrollState()
    val threshold = with(LocalDensity.current) { 40.dp.toPx() }
    val scrolled by remember { derivedStateOf { scroll.value > threshold } }
    Screen(title, scrolled, root) { padding ->
        Column(
            Modifier.fillMaxSize().imePadding().verticalScroll(scroll).padding(padding)
                .padding(horizontal = Vleer.margin),
            verticalArrangement = Arrangement.spacedBy(Vleer.gap),
        ) {
            PageTitle(title)
            content()
        }
    }
}

@Composable
private fun Group(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().clip(Vleer.panel).background(Vleer.element), content = content)
}

@Composable
fun Section(title: String, content: @Composable ColumnScope.() -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
        SectionTitle(title)
        Group(content)
    }
}

@Composable
fun Divider() {
    Box(Modifier.fillMaxWidth().height(1.dp).separator(Vleer.gap + 24.dp + Vleer.gap))
}

@Composable
private fun RatioBar(ratio: Float) {
    Box(
        Modifier.fillMaxWidth().height(2.dp).background(Vleer.elementHover).drawBehind {
            drawRect(Vleer.accent, size = Size(size.width * ratio.coerceIn(0f, 1f), size.height))
        },
    )
}

@Composable
fun Note(text: String, color: Color = Vleer.textSecondary) {
    Text(text, color = color, style = Type.subtext)
}

@Composable
fun LinkRow(
    icon: Int,
    title: String,
    subtitle: String? = null,
    color: Color = Vleer.text,
    onClick: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).heightIn(min = 56.dp)
            .padding(horizontal = Vleer.gap, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        VIcon(icon, color)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Line(title, color)
            if (!subtitle.isNullOrEmpty()) Line(subtitle, Vleer.textSecondary, Type.subtext)
        }
        VIcon(R.drawable.ic_arrow_right, Vleer.textMuted)
    }
}

@Composable
private fun ValueRow(title: String, value: String) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).padding(horizontal = Vleer.gap, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, color = Vleer.text, style = Type.body)
        Text(
            value,
            Modifier.weight(1f),
            color = Vleer.textSecondary,
            style = Type.subtext,
            textAlign = TextAlign.End,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun ControlRow(title: String, detail: String? = null, control: @Composable () -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = Vleer.gap, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = Vleer.gapSmall), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, color = Vleer.text, style = Type.body)
            if (!detail.isNullOrEmpty()) Note(detail)
        }
        control()
    }
}

@Composable
private fun ToggleRow(title: String, detail: String?, value: Boolean, onChange: (Boolean) -> Unit) {
    ControlRow(title, detail) {
        Switch(value, onChange, colors = SwitchDefaults.colors(checkedTrackColor = Vleer.accent))
    }
}

@Composable
private fun Pill(title: String, color: Color = Vleer.text, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.height(40.dp).clip(CircleShape).background(Vleer.elementHover)
            .clickable(enabled = enabled, onClick = onClick).padding(horizontal = Vleer.gap),
        contentAlignment = Alignment.Center,
    ) {
        Text(title, color = if (enabled) color else Vleer.textSecondary, style = Type.body, maxLines = 1)
    }
}

@Composable
private fun <T> Picker(
    options: List<T>,
    selected: T,
    label: (T) -> String,
    detail: (T) -> String? = { null },
    onSelect: (T) -> Unit,
) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.height(40.dp).clip(CircleShape).background(Vleer.elementHover).clickable { open = true }
                .padding(horizontal = Vleer.gap),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label(selected), color = Vleer.textSecondary, style = Type.body, maxLines = 1)
            VIcon(R.drawable.ic_chevron_down, Vleer.textSecondary, 16.dp)
        }
        DropdownMenu(open, { open = false }, Modifier.flush(), containerColor = Vleer.element) {
            options.forEach { option ->
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(label(option), style = Type.body)
                            detail(option)?.let { Note(it) }
                        }
                    },
                    leadingIcon = { if (option == selected) VIcon(R.drawable.ic_check) else Spacer(Modifier.size(24.dp)) },
                    onClick = {
                        open = false
                        onSelect(option)
                    },
                )
            }
        }
    }
}

@Composable
private fun Field(
    title: String,
    value: String,
    onChange: (String) -> Unit,
    prompt: String = "",
    detail: String? = null,
    secret: Boolean = false,
    keyboard: KeyboardType = KeyboardType.Text,
    enabled: Boolean = true,
) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.fillMaxWidth().height(52.dp).clip(CircleShape).background(Vleer.element)
                .padding(horizontal = 20.dp),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(title, color = Vleer.text, style = Type.body)
            BasicTextField(
                value,
                onChange,
                Modifier.weight(1f),
                enabled = enabled,
                singleLine = true,
                textStyle = Type.body.copy(color = Vleer.textSecondary, textAlign = TextAlign.End),
                cursorBrush = SolidColor(Vleer.accent),
                keyboardOptions = KeyboardOptions(
                    keyboardType = if (secret) KeyboardType.Password else keyboard,
                    autoCorrectEnabled = false,
                ),
                visualTransformation = if (secret) PasswordVisualTransformation() else VisualTransformation.None,
                decorationBox = { field ->
                    Box(contentAlignment = Alignment.CenterEnd) {
                        if (value.isEmpty()) Line(prompt, Vleer.border)
                        field()
                    }
                },
            )
        }
        if (detail != null) Box(Modifier.padding(horizontal = 20.dp)) { Note(detail) }
    }
}

@Composable
private fun NumberField(value: Float, range: ClosedFloatingPointRange<Float>, decimals: Int, modifier: Modifier, onCommit: (Float) -> Unit) {
    fun format(number: Float) = String.format(Locale.US, "%.${decimals}f", number)
    var text by remember { mutableStateOf(format(value)) }
    var focused by remember { mutableStateOf(false) }
    val manager = LocalFocusManager.current
    LaunchedEffect(value) { if (!focused) text = format(value) }
    BasicTextField(
        text,
        { text = it },
        modifier.height(36.dp).clip(CircleShape).background(Vleer.elementHover).onFocusChanged {
            if (focused && !it.isFocused) {
                val next = (text.replace(',', '.').toFloatOrNull() ?: value).coerceIn(range)
                text = format(next)
                onCommit(next)
            }
            focused = it.isFocused
        },
        singleLine = true,
        textStyle = Type.subtext.copy(color = Vleer.textSecondary, textAlign = TextAlign.Center),
        cursorBrush = SolidColor(Vleer.accent),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal, imeAction = ImeAction.Done),
        keyboardActions = KeyboardActions(onDone = { manager.clearFocus() }),
        decorationBox = { field -> Box(contentAlignment = Alignment.Center) { field() } },
    )
}

@Composable
fun StatusList(modifier: Modifier = Modifier) {
    val messages = Store.live("status", 700, emptyList()) { statusMessages() }
    if (messages.isEmpty()) return
    Column(modifier.fillMaxWidth().clip(Vleer.panel).background(Vleer.element)) {
        messages.forEach { message ->
            Column(
                Modifier.fillMaxWidth().padding(horizontal = Vleer.gap, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
            ) {
                Note(message.text, if (message.warning) Vleer.warning else Vleer.text)
                message.ratio?.let { RatioBar(it) }
            }
        }
    }
}

@Composable
fun Settings() {
    val navigation = LocalNavigation.current
    val servers = Store.watch { Store.servers() }.map { it.first }
    Page("Settings") {
        StatusList()
        Group {
            LinkRow(R.drawable.ic_library, "General") { navigation.open("settings", "general") }
            Divider()
            LinkRow(R.drawable.ic_note, "Appearance") { navigation.open("settings", "appearance") }
        }
        Group {
            LinkRow(R.drawable.ic_play, "Playback") { navigation.open("settings", "playback") }
            Divider()
            LinkRow(R.drawable.ic_settings, "Equalizer", "Parametric, 10 bands") {
                navigation.open("settings", "equalizer")
            }
        }
        Group {
            LinkRow(
                R.drawable.ic_remote,
                "OpenSubsonic",
                if (servers.isEmpty()) "None connected" else "${servers.size} connected",
            ) { navigation.open("settings", "servers") }
        }
        Group {
            LinkRow(R.drawable.ic_check, "Privacy") { navigation.open("settings", "privacy") }
            Divider()
            LinkRow(R.drawable.ic_link, "Integrations") { navigation.open("settings", "integrations") }
        }
        Group {
            LinkRow(R.drawable.ic_properties, "About") { navigation.open("settings", "about") }
        }
    }
}

@Composable
fun SettingsDetail(page: String) {
    when (page) {
        "general" -> General()
        "appearance" -> Appearance()
        "playback" -> Playback()
        "equalizer" -> EqualizerPage()
        "servers" -> Servers()
        "privacy" -> Privacy()
        "integrations" -> Integrations()
        else -> About()
    }
}

private val mediaPermissions = if (Build.VERSION.SDK_INT >= 33) {
    arrayOf(Manifest.permission.READ_MEDIA_AUDIO, Manifest.permission.READ_MEDIA_IMAGES)
} else {
    arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
}

@Composable
fun rememberFolderPicker(onProblem: (String?) -> Unit): (String?) -> Unit {
    val context = LocalContext.current
    var replacing by rememberSaveable { mutableStateOf<String?>(null) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocumentTree()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        val id = DocumentsContract.getTreeDocumentId(uri)
        if (!id.startsWith("primary:")) {
            onProblem("Only folders on internal storage can be scanned")
            return@rememberLauncherForActivityResult
        }
        onProblem(null)
        val path = File(Environment.getExternalStorageDirectory(), id.removePrefix("primary:")).path.trimEnd('/')
        val old = replacing
        replacing = null
        Engine.perform {
            if (old == null) {
                addScanFolder(path)
            } else {
                relocateScanFolder(old, path)
                rescan()
            }
        }
        Store.reload("folders")
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { results ->
        if (results.values.all { it }) picker.launch(null) else onProblem("Allow access to your music to scan folders")
    }
    return { replace ->
        replacing = replace
        val granted = mediaPermissions.all {
            context.checkSelfPermission(it) == PackageManager.PERMISSION_GRANTED
        }
        if (granted) picker.launch(null) else permission.launch(mediaPermissions)
    }
}

@Composable
private fun General() {
    val navigation = LocalNavigation.current
    var problem by remember { mutableStateOf<String?>(null) }
    val folders = Store.live("folders", 1000, emptyList()) { scanFolders() }

    val choose = rememberFolderPicker { problem = it }

    Page("General") {
        Section("Library") {
            ControlRow("Add music folder", "Vleer scans these folders for songs") { Pill("Add folder") { choose(null) } }
            folders.forEach { folder ->
                Divider()
                val missing = folder.missing.toInt()
                val available = File(folder.path).canRead()
                ControlRow(
                    folder.path.substringAfterLast('/'),
                    when {
                        !available -> "This folder cannot be opened"
                        missing > 0 -> "${count(missing, "song")} missing from disk"
                        else -> null
                    },
                ) {
                    if (missing > 0 && available) {
                        CircleButton(R.drawable.ic_warning, Modifier.size(40.dp), Vleer.warning, 40.dp) {
                            navigation.open("missing", folder.path)
                        }
                    }
                    Pill("Replace") { choose(folder.path) }
                    CircleButton(R.drawable.ic_x, Modifier.size(40.dp), Vleer.textSecondary, 40.dp) {
                        Engine.perform { removeScanFolder(folder.path) }
                        Store.reload("folders")
                    }
                }
            }
        }
        problem?.let { Note(it, Vleer.warning) }
        Group {
            ControlRow(
                "Force full scan",
                "Reads every file in your folders again, even if it has not changed. Runs in the background",
            ) { Pill("Scan") { Engine.perform { forceRescan() } } }
            Divider()
            ControlRow(
                "Refetch metadata",
                "Downloads song, album and artist info, genres and artwork from OpenMusicMetadata again for your whole library. Runs in the background and can take a while",
            ) { Pill("Refetch") { Engine.perform { refetchMetadata() } } }
        }
        StatusList()
    }
}

@Composable
private fun Appearance() {
    val appearance by Engine.appearance.collectAsState()
    val options = Store.read("fft", emptyList()) { fftOptions() }
    Page("Appearance") {
        Section("Visualizer") {
            ToggleRow("Show playing animation", "Animate bars next to the current song", appearance.visualizer) {
                Engine.setAppearance(appearance.copy(visualizer = it))
            }
        }
        Section("Spectrum") {
            ToggleRow("Show spectrum", "Display live frequency bars in the player", appearance.spectrum) {
                Engine.setAppearance(appearance.copy(spectrum = it))
            }
            if (appearance.spectrum) {
                Divider()
                ToggleRow("Show peak caps", "Keep a marker at the highest point of each bar", appearance.peakCaps) {
                    Engine.setAppearance(appearance.copy(peakCaps = it))
                }
                Divider()
                ToggleRow(
                    "Transient emphasis",
                    "Only react to sudden jumps in volume instead of following it smoothly",
                    appearance.emphasizeBeats,
                ) { Engine.setAppearance(appearance.copy(emphasizeBeats = it)) }
                Divider()
                ControlRow("Spectrum detail", "FFT size. Larger shows more bass detail but reacts slower") {
                    fun parts(size: UInt) =
                        options.firstOrNull { it.size == size }?.label?.split(" (", limit = 2) ?: listOf("$size")
                    Picker(
                        options.map { it.size },
                        appearance.fftSize,
                        { parts(it).first() },
                        { size -> parts(size).getOrNull(1)?.removeSuffix(")")?.replaceFirstChar(Char::uppercase) },
                    ) { Engine.setAppearance(appearance.copy(fftSize = it)) }
                }
            }
        }
    }
}

@Composable
private fun QualityRow(kind: QualityKind, title: String, detail: String) {
    var chosen by remember { mutableStateOf<QualityInfo?>(null) }
    val stored = Store.read("quality:$kind", null) { quality(kind) }
    val formats = Store.read("formats", emptyList()) { qualityFormats() }
    val bitrates = Store.read("bitrates", emptyList()) { qualityBitrates() }
    val quality = chosen ?: stored
    fun save(value: QualityInfo) {
        chosen = value
        Engine.perform { setQuality(kind, value) }
    }
    Column {
        ControlRow(title, detail)
        if (quality != null) {
            Row(
                Modifier.padding(horizontal = Vleer.gap).padding(bottom = 12.dp),
                horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
            ) {
                Picker(formats, quality.format, { if (it == "original") "Original" else it.uppercase() }) {
                    save(quality.copy(format = it))
                }
                if (quality.format != "original") {
                    Picker(bitrates, quality.bitrate, { "$it kbps" }) { save(quality.copy(bitrate = it)) }
                }
            }
        }
    }
}

@Composable
private fun Playback() {
    Page("Playback") {
        Section("Quality") {
            QualityRow(
                QualityKind.STREAM,
                "Streaming quality",
                "Sound quality when playing songs from a server. Songs that are already smaller stay as they are",
            )
            Divider()
            QualityRow(
                QualityKind.DOWNLOAD,
                "Download quality",
                "Sound quality of downloaded songs. Songs you download stay available offline",
            )
        }
    }
}

@Composable
private fun EqualizerPage() {
    var bands by remember { mutableStateOf(Equalizer.bands) }
    fun commit(next: Bands) {
        bands = next
        Equalizer.bands = next
        Engine.perform { setEqualizer(next.enabled, next.frequencies, next.gains, next.qValues) }
    }
    fun <T> List<T>.with(index: Int, value: T) = toMutableList().also { it[index] = value }
    Page("Equalizer") {
        Group {
            ToggleRow("Enabled", null, bands.enabled) {
                commit(Bands(it, bands.frequencies, bands.gains, bands.qValues))
            }
        }
        Column(
            Modifier.fillMaxWidth().clip(Vleer.panel).background(Vleer.element).padding(Vleer.gap),
            verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
        ) {
            Row(horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
                val style = Modifier
                Text("Freq", style.width(64.dp), color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
                Text("Gain", style.weight(1f), color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
                Text("dB", style.width(60.dp), color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
                Text("Q", style.width(56.dp), color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
            }
            bands.gains.indices.forEach { index ->
                Row(
                    horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    NumberField(bands.frequencies[index].toFloat(), 20f..20000f, 0, Modifier.width(64.dp)) {
                        commit(Bands(bands.enabled, bands.frequencies.with(index, it.roundToInt()), bands.gains, bands.qValues))
                    }
                    Slider(
                        bands.gains[index],
                        {
                            val gain = (it * 10).roundToInt() / 10f
                            bands = Bands(bands.enabled, bands.frequencies, bands.gains.with(index, gain), bands.qValues)
                        },
                        Modifier.weight(1f).height(36.dp),
                        valueRange = -12f..12f,
                        onValueChangeFinished = { commit(bands) },
                    )
                    NumberField(bands.gains[index], -12f..12f, 1, Modifier.width(60.dp)) {
                        commit(Bands(bands.enabled, bands.frequencies, bands.gains.with(index, it), bands.qValues))
                    }
                    NumberField(bands.qValues[index], 0.2f..12f, 2, Modifier.width(56.dp)) {
                        commit(Bands(bands.enabled, bands.frequencies, bands.gains, bands.qValues.with(index, it)))
                    }
                }
            }
        }
        VButton("Reset", R.drawable.ic_eraser, Modifier.fillMaxWidth()) {
            commit(Bands(bands.enabled, bands.frequencies, bands.gains.map { 0f }, bands.qValues))
        }
    }
}

@Composable
private fun Servers() {
    val navigation = LocalNavigation.current
    LaunchedEffect(Unit) {
        while (true) {
            Store.reload("servers", "usage")
            delay(700)
        }
    }
    val servers = Store.watch { Store.servers() }
    val usage = Store.read("usage", null) { downloadUsage() }
    Page("OpenSubsonic") {
        Note("Mixes songs and playlists from Subsonic and OpenSubsonic servers into your library")
        Group {
            if (servers.isEmpty()) Box(Modifier.padding(Vleer.gap)) { Note("No servers connected") }
            servers.forEachIndexed { index, (server, state) ->
                val failed = state?.failed == true
                LinkRow(
                    if (failed) R.drawable.ic_warning else R.drawable.ic_remote,
                    server.name,
                    state?.detail ?: server.url,
                    if (failed) Vleer.warning else Vleer.text,
                ) { navigation.open("server", server.id) }
                state?.ratio?.let { RatioBar(it) }
                if (index < servers.lastIndex) Divider()
            }
        }
        Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
            VButton("Add server", R.drawable.ic_plus, Modifier.fillMaxWidth()) { navigation.open("serverForm") }
            if (servers.isNotEmpty()) {
                VButton("Sync All", R.drawable.ic_download, Modifier.fillMaxWidth()) { Engine.perform { syncAll() } }
            }
        }
        Group {
            val text = usage?.let {
                if (it.count == 0UL) {
                    "Nothing downloaded yet"
                } else {
                    val megabytes = String.format(Locale.US, "%.1f", it.bytes.toDouble() / 1_048_576)
                    "${count(it.count.toInt(), "song")} · $megabytes MB"
                }
            }
            ControlRow("Downloads", text) { Pill("Remove all") { Engine.perform { removeAllDownloads() } } }
        }
    }
}

@Composable
fun ServerDetail(id: String) {
    val navigation = LocalNavigation.current
    val scope = rememberCoroutineScope()
    LaunchedEffect(id) {
        while (true) {
            Store.reload("servers")
            delay(700)
        }
    }
    val entry = Store.watch { Store.servers() }.firstOrNull { it.first.id == id }
    val server = entry?.first
    val state = entry?.second
    var removal by remember { mutableStateOf<String?>(null) }
    val current = server ?: return

    Page(current.name) {
        Group {
            ValueRow("Address", current.url)
            Divider()
            ValueRow("User", current.username ?: "None")
            Divider()
            ValueRow("Songs", current.songCount.toString())
            Divider()
            ValueRow("Last Synced", current.lastSynced ?: "Never")
        }
        state?.let {
            Note(it.detail, if (it.failed) Vleer.warning else Vleer.textSecondary)
            it.ratio?.let { ratio -> RatioBar(ratio) }
        }
        Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
            VButton("Sync", R.drawable.ic_download, Modifier.fillMaxWidth()) { Engine.perform { syncServer(id) } }
            VButton("Edit", R.drawable.ic_properties, Modifier.fillMaxWidth()) { navigation.open("serverEdit", id) }
        }
        Group {
            ToggleRow(
                "Server scrobbles",
                "Turn on if this server already forwards your plays to Last.fm or ListenBrainz. Vleer then skips its own submissions for songs from this server",
                current.scrobbles,
            ) { value -> Engine.perform { setServerScrobbles(id, value) } }
        }
        VButton("Remove Server", R.drawable.ic_trash, Modifier.fillMaxWidth(), Variant.DESTRUCTIVE) {
            scope.launch {
                val only = withContext(Dispatchers.IO) { runCatching { Engine.core.songsOnlyOnServer(id) }.getOrNull() }
                removal = when {
                    only == null -> "Songs from this server leave your library."
                    only.used > 0 -> "Removing it drops ${only.songs} songs only found here. ${only.used} are favorites, pinned or in playlists"
                    else -> "Removing it drops ${only.songs} songs only found here"
                }
            }
        }
    }

    removal?.let { message ->
        AlertDialog(
            onDismissRequest = { removal = null },
            containerColor = Vleer.element,
            title = { Text("Remove ${current.name}?", style = Type.sectionTitle) },
            text = { Note(message) },
            confirmButton = {
                TextButton({
                    removal = null
                    Engine.perform { removeServer(id) }
                    navigation.popBackStack()
                }) { Text("Remove Server", color = Vleer.destructive, style = Type.body) }
            },
            dismissButton = { TextButton({ removal = null }) { Text("Cancel", style = Type.body) } },
        )
    }
}

@Composable
fun ServerForm(id: String?) {
    if (id == null) {
        ServerFields(null, "", "", "", "")
    } else {
        val server = Store.watch { Store.servers() }.firstOrNull { it.first.id == id }?.first
        server?.let { ServerFields(id, it.name, it.url, it.username.orEmpty(), it.auth) }
    }
}

@Composable
private fun ServerFields(id: String?, initialName: String, initialUrl: String, initialUser: String, auth: String) {
    val navigation = LocalNavigation.current
    var name by rememberSaveable { mutableStateOf(initialName) }
    var url by rememberSaveable { mutableStateOf(initialUrl) }
    var username by rememberSaveable { mutableStateOf(initialUser) }
    var password by remember { mutableStateOf("") }
    var apiKey by remember { mutableStateOf("") }
    var plain by rememberSaveable { mutableStateOf(auth == "password") }
    var state by remember { mutableStateOf<ConnectState>(ConnectState.Idle) }
    val connecting = state is ConnectState.Connecting
    val usesKey = auth == "apikey"
    val incomplete = url.isBlank() || (id == null && apiKey.isEmpty() && (username.isEmpty() || password.isEmpty()))

    LaunchedEffect(Unit) { Engine.core.resetConnectState() }
    LaunchedEffect(connecting) {
        while (connecting) {
            delay(300)
            state = Engine.core.connectState()
            if (state is ConnectState.Connected) {
                Engine.core.resetConnectState()
                navigation.popBackStack()
                break
            }
        }
    }

    Page(if (id == null) "Add Server" else "Edit Server") {
        Field("Name", name, { name = it }, "Defaults to the address", "Shown in this list and when you hover a song's source icon")
        Field(
            "Address",
            url,
            { url = it },
            "https://music.example.com",
            if (id == null) "Any Subsonic or OpenSubsonic server" else "To use another address, remove this server and add it again",
            keyboard = KeyboardType.Uri,
            enabled = id == null,
        )
        Field("Username", username, { username = it }, "Username", "Not needed with an API key")
        Field(
            "Password",
            password,
            { password = it },
            if (id != null && !usesKey) "Leave empty to keep" else "Password",
            "Not needed with an API key",
            secret = true,
        )
        Field(
            "API key",
            apiKey,
            { apiKey = it },
            if (usesKey) "Leave empty to keep" else "API key",
            "Optional, if your server supports it",
            secret = true,
        )
        Group {
            ToggleRow(
                "Allow plain password login",
                "Only for servers without token login. Your password is sent readably, so use https",
                plain,
            ) { plain = it }
        }
        VButton(
            when {
                connecting -> "Connecting…"
                id == null -> "Connect"
                else -> "Save"
            },
            R.drawable.ic_link,
            Modifier.fillMaxWidth(),
            Variant.ACCENT,
            !incomplete && !connecting,
        ) {
            state = ConnectState.Connecting
            Engine.core.saveServer(id, ServerDraft(name, url, username, password, apiKey, plain))
        }
        (state as? ConnectState.Failed)?.let { Note("Error: ${it.message}", Vleer.destructive) }
    }
}

@Composable
private fun Privacy() {
    Page("Privacy") { TelemetrySection() }
}

@Composable
fun TelemetrySection() {
    val uri = LocalUriHandler.current
    var chosen by remember { mutableStateOf<Boolean?>(null) }
    val stored = Store.read("telemetry", false) { telemetryEnabled() }
    Section("Telemetry") {
        ToggleRow("Share usage statistics", "Sends only OS, app version and song count", chosen ?: stored) {
            chosen = it
            Engine.perform { setTelemetryEnabled(it) }
        }
        Divider()
        ControlRow("View public dashboard", "See exactly what is shared") {
            Pill("Open") { uri.openUri("https://vleer.app/stats") }
        }
    }
}

@Composable
private fun Integrations() {
    val info = Store.read("integrations", null) { integrations() }
    Page("Integrations") {
        info?.let {
            ScrobblePoint(it.scrobbleThreshold)
            Lastfm(it) { Store.reload("integrations") }
            Listenbrainz(it) { Store.reload("integrations") }
        }
    }
}

@Composable
private fun ScrobblePoint(initial: Float) {
    var threshold by remember { mutableFloatStateOf(initial) }
    fun commit(value: Float) {
        threshold = value
        Engine.perform { setScrobbleThreshold(value) }
    }
    Section("Scrobbling") {
        ControlRow("Scrobble point", "How much of a song must play before it scrobbles") {
            Row(
                Modifier.height(36.dp).clip(CircleShape).background(Vleer.elementHover).padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                NumberField((threshold * 100).roundToInt().toFloat(), 5f..100f, 0, Modifier.width(36.dp)) {
                    commit(it / 100)
                }
                Note("%")
            }
        }
        Slider(
            threshold,
            { threshold = it },
            Modifier.padding(horizontal = Vleer.gap).padding(bottom = 12.dp),
            valueRange = 0.05f..1f,
            onValueChangeFinished = { commit(threshold) },
        )
    }
}

@Composable
private fun Lastfm(info: IntegrationsInfo, reload: () -> Unit) {
    val uri = LocalUriHandler.current
    val scope = rememberCoroutineScope()
    var status by remember { mutableStateOf<String?>(null) }
    var connecting by remember { mutableStateOf(false) }
    fun connect() {
        if (connecting) return
        connecting = true
        status = "Requesting authorization…"
        scope.launch {
            try {
                val authorization = withContext(Dispatchers.IO) { Engine.core.lastfmAuthorize() }
                uri.openUri(authorization.url)
                status = "Waiting for authorization in your browser…"
                repeat(40) {
                    delay(3000)
                    if (withContext(Dispatchers.IO) { Engine.core.lastfmComplete(authorization.token) }) {
                        status = null
                        reload()
                        return@launch
                    }
                }
                status = "Error: Authorization timed out"
            } catch (error: Exception) {
                status = "Error: ${errorText(error)}"
            } finally {
                connecting = false
            }
        }
    }
    Section("Last.fm") {
        when {
            !info.lastfmConfigured -> ControlRow("Last.fm unavailable", "Last.fm is not configured for this build")
            info.lastfmConnected -> ControlRow(
                "Disconnect account",
                info.lastfmUsername?.let { "Connected as $it" } ?: "Connected",
            ) {
                Pill("Log out") {
                    Engine.perform { lastfmLogout() }
                    scope.launch {
                        delay(300)
                        reload()
                    }
                }
            }

            else -> ControlRow("Connect account", status ?: "Not connected") {
                Pill(if (connecting) "Connecting…" else "Connect", if (connecting) Vleer.text else Vleer.accent) { connect() }
            }
        }
    }
}

@Composable
private fun Listenbrainz(info: IntegrationsInfo, reload: () -> Unit) {
    val scope = rememberCoroutineScope()
    var url by remember { mutableStateOf(info.listenbrainzUrl) }
    var token by remember { mutableStateOf("") }
    var status by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf(false) }
    Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
        SectionTitle("ListenBrainz")
        Field(
            "Server",
            url,
            {
                url = it
                Engine.perform { setListenbrainzUrl(it) }
            },
            "https://api.listenbrainz.org",
            "ListenBrainz, Koito or Maloja API URL",
            keyboard = KeyboardType.Uri,
        )
        if (info.listenbrainzConnected) {
            Group {
                ControlRow("Disconnect account", info.listenbrainzUsername?.let { "Connected as $it" } ?: "Connected") {
                    Pill("Log out") {
                        Engine.perform { listenbrainzLogout() }
                        scope.launch {
                            delay(300)
                            reload()
                        }
                    }
                }
            }
        } else {
            Field("User token", token, { token = it }, "User token", secret = true)
            VButton(
                if (checking) "Checking token…" else "Connect",
                R.drawable.ic_link,
                Modifier.fillMaxWidth(),
                enabled = token.isNotEmpty() && !checking,
            ) {
                checking = true
                status = null
                scope.launch {
                    runCatching { withContext(Dispatchers.IO) { Engine.core.listenbrainzConnect(token) } }
                        .onSuccess {
                            token = ""
                            reload()
                        }
                        .onFailure { status = "Error: ${errorText(it)}" }
                    checking = false
                }
            }
            status?.let { Note(it, Vleer.destructive) }
        }
    }
}

@Composable
private fun About() {
    val uri = LocalUriHandler.current
    val about = remember { aboutInfo() }
    Page("About") {
        Image(painterResource(R.drawable.logo), null, Modifier.size(96.dp))
        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text("Vleer", color = Vleer.text, style = Type.sectionTitle)
            Note(about.description)
            Note(about.license)
        }
        Section("About") {
            ControlRow("Version", "Current version: ${about.version}")
            Divider()
            ControlRow("Source code", "Vleer is free and open source on GitHub") {
                Pill("GitHub") { uri.openUri(about.repository) }
            }
            Divider()
            ControlRow("Website", "News, downloads and documentation") {
                Pill("vleer.app") { uri.openUri(about.website) }
            }
        }
    }
}

@Composable
fun Missing(folder: String) {
    val scope = rememberCoroutineScope()
    var selected by remember { mutableStateOf(emptySet<String>()) }
    var grouping by rememberSaveable { mutableStateOf("None") }
    var search by rememberSaveable { mutableStateOf("") }
    var removing by remember { mutableStateOf(false) }
    val files = Store.read("missing:$folder", emptyList()) { missingFiles(folder) }
    val term = search.trim()
    val visible = if (term.isEmpty()) {
        files
    } else {
        files.filter { file -> listOf(file.title, file.artist, file.album, file.path).any { it.contains(term, true) } }
    }
    fun key(file: MissingFile) = when (grouping) {
        "Album" -> file.album.ifEmpty { "Unknown" }
        "Artist" -> file.artist.ifEmpty { "Unknown" }
        "Folder" -> file.relativePath.substringBeforeLast('/', "").ifEmpty { "/" }
        else -> ""
    }
    fun toggle(paths: List<String>) {
        selected = if (selected.containsAll(paths)) selected - paths.toSet() else selected + paths
    }
    val state = rememberLazyListState()
    val scrolled by rememberScrolled(state)

    Screen("Missing songs", scrolled) { padding ->
        LazyColumn(
            Modifier.fillMaxSize(),
            state,
            contentPadding = PaddingValues(top = padding.calculateTopPadding(), bottom = padding.calculateBottomPadding()),
        ) {
            item {
                Column(
                    Modifier.padding(horizontal = Vleer.margin).padding(bottom = Vleer.gapSmall),
                    verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
                ) {
                    PageTitle("Missing songs")
                    SearchField(search, "Search missing songs", { search = it })
                    Note("${folder.substringAfterLast('/')} · ${count(files.size, "song")}")
                    Row(horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
                        val all = visible.isNotEmpty() && visible.all { it.path in selected }
                        Pill(if (all) "Deselect all" else "Select all") { toggle(visible.map { it.path }) }
                        Picker(listOf("None", "Album", "Artist", "Folder"), grouping, { "Group: $it" }) { grouping = it }
                        if (removing) {
                            Pill("Removing…", enabled = false) {}
                        } else if (selected.isNotEmpty()) {
                            Pill("Remove ${selected.size}", Vleer.destructive) {
                                val paths = selected.toList()
                                removing = true
                                scope.launch {
                                    withContext(Dispatchers.IO) { runCatching { Engine.core.forgetMissingFiles(paths) } }
                                    removing = false
                                    selected = emptySet()
                                    Store.reload("missing:$folder")
                                }
                            }
                        }
                    }
                }
            }
            if (files.isEmpty()) item { EmptyState(R.drawable.ic_songs, "No missing songs") }
            val groups = if (grouping == "None") listOf("" to visible) else visible.groupBy(::key).toSortedMap().toList()
            groups.forEach { (name, entries) ->
                if (name.isNotEmpty()) {
                    item {
                        Text(
                            "$name · ${entries.size}",
                            Modifier.fillMaxWidth().clickable { toggle(entries.map { it.path }) }
                                .padding(horizontal = Vleer.margin, vertical = Vleer.gapSmall),
                            color = if (entries.all { it.path in selected }) Vleer.accent else Vleer.textSecondary,
                            style = Type.body,
                        )
                    }
                }
                items(entries, key = { it.path }) { file ->
                    val chosen = file.path in selected
                    Row(
                        Modifier.fillMaxWidth().clickable { toggle(listOf(file.path)) }
                            .padding(horizontal = Vleer.margin, vertical = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Cover(file.imageId, Modifier.size(Vleer.rowArt))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                            Line(file.title, if (chosen) Vleer.accent else Vleer.text)
                            Line(file.artist, Vleer.textSecondary, Type.subtext)
                            Line(file.relativePath, Vleer.textSecondary, Type.subtext)
                        }
                        if (chosen) VIcon(R.drawable.ic_check, Vleer.accent)
                    }
                }
            }
        }
    }
}
