package app.vleerapp.vleer.ui

import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.offset
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.ui.layout.layout
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.layout.Layout
import kotlinx.coroutines.delay
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.AnimatedVisibility
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.scaleOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.grid.LazyGridState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.constrainHeight
import androidx.compose.ui.unit.constrainWidth
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Covers
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.SongInfo
import uniffi.vleer_ffi.SourceBadge
import uniffi.vleer_ffi.SourceBadges
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.roundToInt

val LocalBottomInset = staticCompositionLocalOf { 0.dp }

fun Modifier.flush() = layout { measurable, constraints ->
    val placeable = measurable.measure(constraints)
    val crop = 8.dp.roundToPx()
    layout(placeable.width, placeable.height - crop * 2) { placeable.place(0, -crop) }
}

fun formatSeconds(value: Double): String {
    val total = value.roundToInt().coerceAtLeast(0)
    return "%d:%02d".format(total / 60, total % 60)
}

fun formatTotal(milliseconds: Long): String {
    val total = (milliseconds / 1000).coerceAtLeast(0)
    val hours = total / 3600
    val minutes = total % 3600 / 60
    return if (hours > 0) "${hours}h ${minutes}m" else "${minutes}m ${total % 60}s"
}

fun count(value: Int, noun: String) = "$value $noun${if (value == 1) "" else "s"}"

@Composable
fun VIcon(@DrawableRes icon: Int, tint: Color = Vleer.text, size: Dp = 24.dp, label: String? = null) {
    Icon(painterResource(icon), contentDescription = label, tint = tint, modifier = Modifier.size(size))
}

private val playShapes = listOf(
    floatArrayOf(5.333f, 2.667f, 6.667f, 2.667f, 6.667f, 13.333f, 5.333f, 13.333f),
    floatArrayOf(
        6.667f, 4f, 8f, 4f, 8f, 6f, 9.333f, 6f, 9.333f, 7.333f, 10.667f, 7.333f, 10.667f, 8.667f,
        9.333f, 8.667f, 9.333f, 10f, 8f, 10f, 8f, 12f, 6.667f, 12f,
    ),
)

private val pauseShapes = listOf(
    floatArrayOf(3.333f, 2.667f, 6.667f, 2.667f, 6.667f, 13.333f, 3.333f, 13.333f),
    floatArrayOf(
        9.333f, 2.667f, 11f, 2.667f, 12.667f, 2.667f, 12.667f, 6.222f, 12.667f, 9.778f, 12.667f, 13.333f,
        11f, 13.333f, 9.333f, 13.333f, 9.333f, 10.667f, 9.333f, 8f, 9.333f, 5.333f, 9.333f, 4f,
    ),
)

@Composable
fun PlayPauseIcon(playing: Boolean, size: Dp = 24.dp, color: Color = Vleer.text) {
    val progress by animateFloatAsState(if (playing) 1f else 0f, tween(300), label = "playPause")
    Canvas(Modifier.size(size)) {
        val scale = this.size.minDimension / 16f
        val path = Path()
        playShapes.forEachIndexed { shape, from ->
            val to = pauseShapes[shape]
            for (index in 0 until from.size / 2) {
                val end = minOf(index, to.size / 2 - 1)
                val x = (from[index * 2] + (to[end * 2] - from[index * 2]) * progress) * scale
                val y = (from[index * 2 + 1] + (to[end * 2 + 1] - from[index * 2 + 1]) * progress) * scale
                if (index == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            path.close()
        }
        drawPath(path, color)
    }
}

@Composable
fun Cover(imageId: String?, modifier: Modifier = Modifier, circular: Boolean = false, large: Boolean = false) {
    val coverVersion by Engine.covers.collectAsState()
    var image by remember(imageId, large) { mutableStateOf(imageId?.let { Covers.cached(it, large) }) }
    LaunchedEffect(imageId, large, coverVersion) {
        if (imageId != null) Covers.load(imageId, large)?.let { image = it }
    }
    Box(
        modifier.aspectRatio(1f).clip(if (circular) CircleShape else RectangleShape).background(Vleer.element),
        contentAlignment = Alignment.Center,
    ) {
        val shown = image
        if (shown == null) {
            VIcon(R.drawable.ic_note, Vleer.textMuted)
        } else {
            Image(shown, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
        }
    }
}

@Composable
fun Line(
    text: String,
    color: Color = Vleer.text,
    style: TextStyle = Type.body,
    modifier: Modifier = Modifier,
) {
    Text(text, modifier, color = color, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

fun Modifier.separator(start: Dp = 0.dp, top: Boolean = false, bottom: Boolean = true) = drawBehind {
    val line = 1.dp.toPx()
    val left = start.toPx()
    val size = Size(this.size.width - left, line)
    if (bottom) drawRect(Vleer.elementHover, Offset(left, this.size.height - line), size)
    if (top) drawRect(Vleer.elementHover, Offset(left, 0f), size)
}

@Composable
fun IconTap(
    @DrawableRes icon: Int,
    tint: Color = Vleer.text,
    modifier: Modifier = Modifier,
    size: Dp = 44.dp,
    iconSize: Dp = 24.dp,
    onClick: () -> Unit,
) {
    Box(modifier.size(size).clip(CircleShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        VIcon(icon, tint, iconSize)
    }
}

@Composable
fun CircleButton(
    @DrawableRes icon: Int,
    modifier: Modifier = Modifier,
    tint: Color = Vleer.text,
    width: Dp = 48.dp,
    onClick: () -> Unit,
) {
    Box(
        modifier.width(width).height(48.dp).clip(CircleShape).background(Vleer.elementHover).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        VIcon(icon, tint)
    }
}

enum class Variant { STANDARD, ACCENT, DESTRUCTIVE }

@Composable
fun VButton(
    title: String,
    @DrawableRes icon: Int?,
    modifier: Modifier = Modifier,
    variant: Variant = Variant.STANDARD,
    enabled: Boolean = true,
    onClick: () -> Unit,
) {
    val content = when (variant) {
        Variant.ACCENT -> Vleer.background
        Variant.DESTRUCTIVE -> Vleer.destructive
        Variant.STANDARD -> Vleer.text
    }
    Button(
        onClick,
        modifier.height(48.dp),
        enabled = enabled,
        colors = ButtonDefaults.buttonColors(
            containerColor = if (variant == Variant.ACCENT) Vleer.accent else Vleer.elementHover,
            contentColor = content,
            disabledContainerColor = Vleer.element,
            disabledContentColor = Vleer.textSecondary,
        ),
        contentPadding = PaddingValues(horizontal = Vleer.gap),
    ) {
        val tint = if (enabled) content else Vleer.textSecondary
        if (icon != null) VIcon(icon, tint)
        Text(title, Modifier.padding(start = if (icon != null) Vleer.gapSmall else 0.dp), style = Type.body, maxLines = 1)
    }
}

@Composable
fun SongRow(
    song: SongInfo,
    current: Boolean,
    onClick: () -> Unit,
    onMenu: (() -> Unit)?,
    modifier: Modifier = Modifier,
    separator: Boolean = true,
    topSeparator: Boolean = false,
    remote: Boolean = false,
    apple: Boolean = false,
) {
    Row(
        modifier.fillMaxWidth()
            .combinedClickable(onClick = onClick, onLongClick = onMenu)
            .padding(horizontal = Vleer.margin)
            .separator(Vleer.rowArt + Vleer.gap, topSeparator, separator)
            .padding(vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(Vleer.rowArt)) {
            Cover(song.imageId, Modifier.fillMaxSize())
            if (current) PlayingBars()
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Line(song.title)
            val sources = Store.watch { if (remote) Store.catalogBadges() else Store.badges(ItemKind.SONG, song.id, apple) }
            BadgedLine(song.artist, sources)
        }
        if (!remote) DownloadStatus(song.id)
        if (onMenu != null) {
            IconTap(R.drawable.ic_dots, Vleer.textSecondary, Modifier.width(32.dp), size = 32.dp, onClick = onMenu)
        } else {
            Spacer(Modifier.width(32.dp))
        }
    }
}

@Composable
private fun DownloadStatus(songId: String) {
    val activity by Engine.activity.collectAsState()
    if (songId in activity.pending) {
        ProgressRing(if (activity.current == songId) activity.ratio else 0f, 16.dp)
    }
}

private val widestBadge = 148.dp

@Composable
fun SourceBadgeView(badge: SourceBadge, modifier: Modifier = Modifier, large: Boolean = false) {
    val tint = if (badge.icon == "warning") {
        Vleer.warning
    } else {
        badge.color?.let { Color(0xFF000000L or it.toLong()) } ?: Vleer.textSecondary
    }
    Row(
        modifier.height(20.dp)
            .background(tint.copy(alpha = 0.14f))
            .padding(horizontal = if (large) 6.dp else 4.dp, vertical = if (large) 2.dp else 0.dp),
        horizontalArrangement = Arrangement.spacedBy(if (large) 4.dp else 3.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        VIcon(iconNamed(badge.icon), tint, if (large) 16.dp else 12.dp)
        Text(badge.name, color = tint, style = Type.badge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

private fun share(wanted: List<Int>, available: Int): IntArray {
    val widths = IntArray(wanted.size)
    var remaining = available.coerceAtLeast(0)
    wanted.indices.sortedBy { wanted[it] }.forEachIndexed { position, index ->
        widths[index] = minOf(wanted[index], remaining / (wanted.size - position))
        remaining -= widths[index]
    }
    return widths
}

@Composable
fun SourceBadgeRow(sources: SourceBadges, modifier: Modifier = Modifier, large: Boolean = false) {
    if (sources.badges.isEmpty()) return
    Layout(
        { sources.badges.forEach { SourceBadgeView(it, large = large) } },
        modifier.clearAndSetSemantics { contentDescription = sources.label },
    ) { badges, constraints ->
        val gap = 4.dp.roundToPx()
        val limit = widestBadge.roundToPx()
        val wanted = badges.map { minOf(it.maxIntrinsicWidth(Constraints.Infinity), limit) }
        val gaps = gap * (badges.size - 1)
        val widths = if (constraints.hasBoundedWidth) share(wanted, constraints.maxWidth - gaps) else wanted.toIntArray()
        val placed = badges.mapIndexed { index, badge -> badge.measure(Constraints(maxWidth = widths[index])) }
        val width = constraints.constrainWidth(placed.sumOf { it.width } + gaps)
        val height = constraints.constrainHeight(placed.maxOf { it.height })
        layout(width, height) {
            var x = 0
            placed.forEach {
                it.placeRelative(x, (height - it.height) / 2)
                x += it.width + gap
            }
        }
    }
}

@Composable
fun BadgedLine(text: String, sources: SourceBadges, modifier: Modifier = Modifier) {
    if (sources.badges.isEmpty()) {
        Line(text, Vleer.textSecondary, Type.subtext, modifier)
        return
    }
    Layout(
        {
            Line(text, Vleer.textSecondary, Type.subtext)
            SourceBadgeRow(sources)
        },
        modifier,
    ) { (label, badges), constraints ->
        val width = constraints.maxWidth
        val gap = if (text.isEmpty()) 0 else 6.dp.roundToPx()
        val reserved = minOf(label.maxIntrinsicWidth(Constraints.Infinity), width * 3 / 10)
        val tail = badges.measure(Constraints(maxWidth = (width - reserved - gap).coerceAtLeast(0)))
        val head = label.measure(Constraints(maxWidth = (width - tail.width - gap).coerceAtLeast(0)))
        val height = maxOf(head.height, tail.height)
        layout(width, height) {
            head.placeRelative(0, (height - head.height) / 2)
            tail.placeRelative(if (text.isEmpty()) 0 else head.width + gap, (height - tail.height) / 2)
        }
    }
}

@DrawableRes
fun iconNamed(name: String) = when (name) {
    "local" -> R.drawable.ic_local
    "downloaded" -> R.drawable.ic_downloaded
    "remote" -> R.drawable.ic_remote
    "apple" -> R.drawable.ic_apple
    "download" -> R.drawable.ic_download
    "warning" -> R.drawable.ic_warning
    else -> R.drawable.ic_note
}

@Composable
fun ProgressRing(progress: Float, size: Dp) {
    val swept by animateFloatAsState(progress, tween(250), label = "ring")
    Canvas(Modifier.size(size)) {
        val stroke = 2.dp.toPx()
        val inset = Offset(stroke / 2, stroke / 2)
        val arc = Size(this.size.width - stroke, this.size.height - stroke)
        drawArc(Vleer.border, 0f, 360f, false, inset, arc, style = Stroke(stroke))
        drawArc(
            Vleer.accent,
            -90f,
            360f * swept.coerceIn(0.04f, 1f),
            false,
            inset,
            arc,
            style = Stroke(stroke, cap = StrokeCap.Round),
        )
    }
}

@Composable
fun PlayingBars() {
    val appearance by Engine.appearance.collectAsState()
    if (!appearance.visualizer) return
    val playback by Engine.player.playback.collectAsState()
    var frame by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(playback.playing) {
        while (playback.playing) {
            withFrameNanos { frame = it.toFloat() }
        }
        frame = 0f
    }
    Canvas(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.5f))) {
        frame
        val levels = if (playback.playing) Engine.player.bands() else FloatArray(4)
        val scale = size.width / 36f
        val inset = 5f * scale
        val gap = 3f * scale
        val width = (size.width - inset * 2 - gap * 3) / 4
        for (index in 0 until 4) {
            val height = size.height * levels[index].coerceIn(0.1f, 0.8f)
            drawRect(Vleer.text, Offset(inset + index * (width + gap), (size.height - height) / 2), Size(width, height))
        }
    }
}

@Composable
fun NavigationRow(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    @DrawableRes icon: Int? = null,
    imageId: String? = null,
    showsArt: Boolean = false,
    circular: Boolean = false,
    arrow: Boolean = true,
    badges: SourceBadges? = null,
    onMenu: (() -> Unit)? = null,
    onClick: () -> Unit,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    Row(
        Modifier.fillMaxWidth()
            .combinedClickable(onClick = onClick, onLongClick = onMenu)
            .then(modifier)
            .heightIn(min = if (showsArt) Vleer.rowArt else 44.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (showsArt) {
            Cover(imageId, Modifier.size(Vleer.rowArt), circular)
        } else if (icon != null) {
            VIcon(icon)
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Line(title)
            if (badges != null) {
                BadgedLine(subtitle.orEmpty(), badges)
            } else if (!subtitle.isNullOrEmpty()) {
                Line(subtitle, Vleer.textSecondary, Type.subtext)
            }
        }
        if (arrow) VIcon(R.drawable.ic_arrow_right, Vleer.textMuted)
        trailing()
    }
}

@Composable
fun MediaCard(
    imageId: String?,
    title: String,
    subtitle: String?,
    modifier: Modifier = Modifier,
    onMenu: (() -> Unit)? = null,
    circular: Boolean = false,
    badges: SourceBadges? = null,
    onClick: () -> Unit,
) {
    Column(
        modifier.combinedClickable(onClick = onClick, onLongClick = onMenu),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Cover(imageId, Modifier.fillMaxWidth(), circular)
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Line(title)
            if (!subtitle.isNullOrEmpty()) Line(subtitle, Vleer.textSecondary, Type.subtext)
            if (badges != null) SourceBadgeRow(badges)
        }
    }
}

@Composable
fun sharedApple(items: List<SourceBadges>): SourceBadges? {
    val apple = Store.watch { Store.catalogBadges() }
    return apple.takeIf { it.badges.isNotEmpty() && items.isNotEmpty() && items.all { item -> item.badges == it.badges } }
}

@Composable
fun SectionTitle(title: String, modifier: Modifier = Modifier, badges: SourceBadges? = null) {
    Row(
        modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(title, color = Vleer.text, style = Type.sectionTitle)
        if (badges != null) SourceBadgeRow(badges, large = true)
    }
}

val LocalRootActions = staticCompositionLocalOf<(@Composable RowScope.() -> Unit)?> { null }

@Composable
fun PageTitle(title: String, modifier: Modifier = Modifier) {
    val actions = LocalRootActions.current
    val text = @Composable { m: Modifier ->
        Text(
            title,
            m,
            color = Vleer.text,
            style = Type.pageTitle,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
    if (actions == null) {
        text(modifier.fillMaxWidth())
    } else {
        Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            text(Modifier.weight(1f))
            Row(horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall), content = actions)
        }
    }
}

@Composable
fun EmptyBlock(content: @Composable () -> Unit) {
    Box(Modifier.fillMaxWidth().height(420.dp), Alignment.Center) { content() }
}

@Composable
fun EmptyState(@DrawableRes icon: Int, title: String, message: String? = null, modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxWidth().padding(Vleer.section),
        verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        VIcon(icon, size = 32.dp)
        Text(title, color = Vleer.text, style = Type.sectionTitle, textAlign = TextAlign.Center)
        if (message != null) {
            Text(message, color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
        }
    }
}

@Composable
fun rememberScrolled(state: LazyListState): State<Boolean> {
    val threshold = with(LocalDensity.current) { 40.dp.toPx() }
    return remember(state) {
        derivedStateOf { state.firstVisibleItemIndex > 0 || state.firstVisibleItemScrollOffset > threshold }
    }
}

@Composable
fun rememberScrolled(state: LazyGridState): State<Boolean> {
    val threshold = with(LocalDensity.current) { 40.dp.toPx() }
    return remember(state) {
        derivedStateOf { state.firstVisibleItemIndex > 0 || state.firstVisibleItemScrollOffset > threshold }
    }
}

fun bottomFade(): Brush {
    val stops = (0..15).map {
        val x = it / 15f
        Vleer.background.copy(alpha = 1f - x * x * x)
    }
    return Brush.verticalGradient(stops.reversed())
}

@Composable
fun Screen(
    title: String,
    scrolled: Boolean = false,
    root: Boolean = false,
    actions: @Composable RowScope.() -> Unit = {},
    overlay: @Composable BoxScope.(PaddingValues) -> Unit = {},
    content: @Composable (PaddingValues) -> Unit,
) {
    val navigation = LocalNavigation.current
    val status = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val bar = if (root) 0.dp else 52.dp
    val padding = PaddingValues(
        top = status + if (root) Vleer.margin else bar + 12.dp,
        bottom = LocalBottomInset.current + Vleer.gap,
    )
    var ready by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(400)
        ready = true
    }
    val shown by animateFloatAsState(if (scrolled && ready) 1f else 0f, tween(300, easing = Ease), label = "title")
    Box(Modifier.fillMaxSize().background(Vleer.background)) {
        CompositionLocalProvider(LocalRootActions provides if (root) actions else null) { content(padding) }
        Box(
            Modifier.fillMaxWidth().height(status + if (root) 16.dp else bar).background(
                Brush.verticalGradient(
                    0f to Vleer.background,
                    0.72f to Vleer.background.copy(alpha = 0.92f),
                    1f to Color.Transparent,
                ),
            ),
        )
        if (!root) {
            Row(
                Modifier.fillMaxWidth().statusBarsPadding().height(bar).padding(horizontal = Vleer.margin),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.width(96.dp)) {
                    CircleButton(R.drawable.ic_arrow_left, Modifier.size(44.dp), width = 44.dp) {
                        navigation.popBackStack()
                    }
                }
                Text(
                    title,
                    Modifier.weight(1f).padding(horizontal = Vleer.gapSmall).graphicsLayer {
                        alpha = shown
                        translationY = (1f - shown) * 12.dp.toPx()
                    },
                    color = Vleer.text,
                    style = Type.body,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(
                    Modifier.width(96.dp),
                    horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall, Alignment.End),
                    content = actions,
                )
            }
        }
        overlay(padding)
    }
}

@Composable
fun SearchField(
    text: String,
    prompt: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    focus: FocusRequester = remember { FocusRequester() },
    reveal: Float = 1f,
    onSearch: () -> Unit = {},
    onFocus: (Boolean) -> Unit = {},
) {
    val manager = LocalFocusManager.current
    var focused by remember { mutableStateOf(false) }
    val height = (48.dp * reveal).coerceAtLeast(2.dp)
    Row(
        modifier.fillMaxWidth().height(height).graphicsLayer { alpha = (reveal * 10f).coerceAtMost(1f) },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.weight(1f).height(height).clip(CircleShape).background(Vleer.element)
                .padding(horizontal = Vleer.gap)
                .graphicsLayer { alpha = ((reveal - 0.6f) / 0.4f).coerceIn(0f, 1f) },
            horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            VIcon(R.drawable.ic_search, Vleer.textSecondary)
            Box(Modifier.weight(1f)) {
                if (text.isEmpty()) Line(prompt, Vleer.textSecondary)
                BasicTextField(
                    text,
                    onChange,
                    Modifier.fillMaxWidth().focusRequester(focus).onFocusChanged {
                        focused = it.isFocused
                        onFocus(it.isFocused)
                    },
                    textStyle = Type.body.copy(color = Vleer.text),
                    singleLine = true,
                    cursorBrush = SolidColor(Vleer.accent),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
                    keyboardActions = KeyboardActions(onSearch = {
                        manager.clearFocus()
                        onSearch()
                    }),
                )
            }
        }
        AnimatedVisibility(
            focused || text.isNotEmpty(),
            enter = expandHorizontally(tween(300)) + fadeIn(tween(300)),
            exit = shrinkHorizontally(tween(300)) + fadeOut(tween(300)),
        ) {
            Box(
                Modifier.padding(start = Vleer.gapSmall).size(48.dp, height).clip(CircleShape)
                    .background(Vleer.element).clickable {
                        onChange("")
                        manager.clearFocus()
                    },
                contentAlignment = Alignment.Center,
            ) {
                VIcon(R.drawable.ic_x)
            }
        }
    }
}

@Composable
fun Segments(options: List<String>, selected: Int, onSelect: (Int) -> Unit, modifier: Modifier = Modifier) {
    val select by rememberUpdatedState(onSelect)
    BoxWithConstraints(modifier.fillMaxWidth().height(36.dp).clip(CircleShape).background(Vleer.element).padding(3.dp)) {
        val width = maxWidth / options.size
        val offset by animateDpAsState(width * selected, spring(0.75f, 500f), label = "segment")
        Box(Modifier.offset(x = offset).width(width).fillMaxHeight().clip(CircleShape).background(Vleer.textMuted))
        Row(
            Modifier.fillMaxSize().pointerInput(options.size) {
                detectHorizontalDragGestures { change, _ ->
                    select((change.position.x / (size.width / options.size)).toInt().coerceIn(0, options.lastIndex))
                }
            },
        ) {
            options.forEachIndexed { index, option ->
                Box(
                    Modifier.weight(1f).fillMaxHeight()
                        .selectable(index == selected, null, null, role = Role.Tab) { select(index) },
                    contentAlignment = Alignment.Center,
                ) {
                    Line(option, if (index == selected) Vleer.text else Vleer.textSecondary, Type.subtext)
                }
            }
        }
    }
}

@Composable
fun ProgressBar(position: Double, duration: Double, enabled: Boolean, onSeek: (Double) -> Unit) {
    var drag by remember { mutableStateOf<Double?>(null) }
    val shown = drag ?: position
    val fraction = if (duration > 0) (shown / duration).coerceIn(0.0, 1.0).toFloat() else 0f
    val seek by rememberUpdatedState(onSeek)
    val labels: @Composable (Color) -> Unit = { color ->
        Row(Modifier.fillMaxSize().padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(formatSeconds(shown), Modifier.weight(1f), color = color, style = Type.subtext)
            Text(formatSeconds(duration), color = color, style = Type.subtext)
        }
    }
    Box(
        Modifier.fillMaxWidth().height(28.dp).background(Vleer.element).drawBehind {
            drawRect(Vleer.accent, size = Size(size.width * fraction, size.height))
        }.pointerInput(duration, enabled) {
            if (!enabled || duration <= 0) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown()
                down.consume()
                fun value(x: Float) = (x / size.width).coerceIn(0f, 1f) * duration
                drag = value(down.position.x)
                var released = false
                try {
                    while (true) {
                        val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                        change.consume()
                        if (!change.pressed) {
                            released = true
                            break
                        }
                        drag = value(change.position.x)
                    }
                } finally {
                    val target = drag
                    drag = null
                    if (released && target != null) seek(target)
                }
            }
        },
    ) {
        labels(Vleer.accent)
        Box(Modifier.fillMaxSize().drawWithContent { clipRect(right = size.width * fraction) { this@drawWithContent.drawContent() } }) {
            labels(Vleer.background)
        }
    }
}

@Composable
fun DashedSlider(value: Float, onChange: (Float) -> Unit, modifier: Modifier = Modifier) {
    val change by rememberUpdatedState(onChange)
    Canvas(
        modifier.height(32.dp).pointerInput(Unit) {
            awaitEachGesture {
                val down = awaitFirstDown()
                down.consume()
                change((down.position.x / size.width).coerceIn(0f, 1f))
                while (true) {
                    val event = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                    if (!event.pressed) break
                    event.consume()
                    change((event.position.x / size.width).coerceIn(0f, 1f))
                }
            }
        },
    ) {
        val thumb = Size(10.dp.toPx(), 16.dp.toPx())
        val offset = (size.width - thumb.width) * value.coerceIn(0f, 1f)
        val middle = size.height / 2
        val dash = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()))
        drawLine(Vleer.border, Offset(0f, middle), Offset(size.width, middle), 2.dp.toPx(), pathEffect = dash)
        drawLine(Vleer.accent, Offset(0f, middle), Offset(offset + thumb.width / 2, middle), 2.dp.toPx(), pathEffect = dash)
        drawRect(Vleer.text, Offset(offset, middle - thumb.height / 2), thumb)
    }
}

val Ease = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)

@Composable
fun AnimatedIcon(@DrawableRes icon: Int, tint: Color = Vleer.text, size: Dp = 24.dp) {
    val color by animateColorAsState(tint, tween(250), label = "tint")
    AnimatedContent(
        icon,
        transitionSpec = {
            fadeIn(tween(250)) + scaleIn(tween(250), 0.6f) togetherWith fadeOut(tween(250)) + scaleOut(tween(250), 0.6f)
        },
        label = "icon",
    ) { VIcon(it, color, size) }
}

fun Modifier.fadingEdges(top: Dp, bottom: Dp) =
    graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen).drawWithContent {
        drawContent()
        val head = top.toPx()
        val tail = bottom.toPx()
        drawRect(
            Brush.verticalGradient(listOf(Color.Transparent, Color.Black), 0f, head),
            size = Size(size.width, head),
            blendMode = BlendMode.DstIn,
        )
        drawRect(
            Brush.verticalGradient(listOf(Color.Black, Color.Transparent), size.height - tail, size.height),
            Offset(0f, size.height - tail),
            Size(size.width, tail),
            blendMode = BlendMode.DstIn,
        )
    }

class MarqueeGroup {
    private val travels = HashMap<Any, Float>()
    private var origin = System.nanoTime()

    fun reset() {
        origin = System.nanoTime()
    }

    fun leave(id: Any) {
        travels.remove(id)
    }

    fun progress(id: Any, travel: Float, appeared: Long, now: Long): Float {
        travels[id] = travel
        val round = (travels.values.maxOrNull() ?: travel) + 3f
        val elapsed = (now - origin) / 1e9f - 5f
        if (elapsed < 0f) return 0f
        val index = floor(elapsed / round)
        val started = origin + ((5f + index * round) * 1e9f).toLong()
        if (started < appeared + 4_500_000_000L) return 0f
        val within = elapsed - index * round
        return if (within >= travel) 1f else within / travel
    }
}

@Composable
fun MarqueeText(text: String, style: TextStyle, color: Color, group: MarqueeGroup, modifier: Modifier = Modifier) {
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val measured = remember(text, style, density) { measurer.measure(text, style, maxLines = 1, softWrap = false) }
    var width by remember { mutableIntStateOf(0) }
    val overflows = width > 0 && measured.size.width > width + 1
    var now by remember { mutableLongStateOf(0L) }
    val id = remember { Any() }
    val appeared = remember(text) { System.nanoTime() }
    DisposableEffect(text) {
        group.reset()
        onDispose { group.leave(id) }
    }
    LaunchedEffect(overflows) {
        while (overflows) withFrameNanos { now = System.nanoTime() }
    }
    Canvas(
        modifier.fillMaxWidth()
            .height(with(density) { measured.size.height.toDp() })
            .onSizeChanged { width = it.width }
            .semantics { contentDescription = text }
            .graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen),
    ) {
        if (!overflows) {
            drawText(measured, color)
            return@Canvas
        }
        val cycle = measured.size.width + 32.dp.toPx()
        val unit = group.progress(id, cycle / 30.dp.toPx(), appeared, now)
        val offset = -(0.5f - 0.5f * cos(PI.toFloat() * unit)) * cycle
        drawText(measured, color, Offset(offset, 0f))
        drawText(measured, color, Offset(offset + cycle, 0f))
        val fade = 8.dp.toPx()
        val strength = minOf(-offset / fade, (cycle + offset) / fade).coerceIn(0f, 1f)
        drawRect(
            Brush.horizontalGradient(
                0f to Color.Black.copy(alpha = 1f - strength),
                fade / size.width to Color.Black,
                1f - fade / size.width to Color.Black,
                1f to Color.Transparent,
            ),
            blendMode = BlendMode.DstIn,
        )
    }
}
