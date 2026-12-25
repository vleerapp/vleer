package app.vleerapp.vleer.ui

import androidx.compose.animation.core.snap
import androidx.compose.animation.core.Spring
import kotlin.math.floor
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.layout.LayoutCoordinates
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import android.os.Build
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredHeight
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.GenericShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import app.vleerapp.vleer.playback.Spectrum
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AudioInfo
import uniffi.vleer_ffi.AudioOrigin
import uniffi.vleer_ffi.RepeatMode
import uniffi.vleer_ffi.SongInfo
import kotlin.math.abs
import kotlin.math.exp
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

private const val COVER = 0
private const val QUEUE = 1
private const val LYRICS = 2

private fun <T> sizeSpring(threshold: T? = null) = spring(1f, 305f, threshold)

private val titleGap = 24.dp

private fun lerp(from: Float, to: Float, amount: Float) = from + (to - from) * amount

private fun ramp(value: Float, from: Float, to: Float) = ((value - from) / (to - from)).coerceIn(0f, 1f)

@Composable
private fun MiniContent(
    song: SongInfo?,
    playing: Boolean,
    modifier: Modifier = Modifier,
    cover: @Composable () -> Unit,
) {
    val group = remember { MarqueeGroup() }
    Row(
        modifier.fillMaxWidth().padding(horizontal = Vleer.gap, vertical = Vleer.gapSmall),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        cover()
        Column(Modifier.weight(1f).padding(start = 12.dp, end = Vleer.gapSmall)) {
            MarqueeText(song?.title ?: "Not Playing", Type.subtextStrong.copy(fontSize = 15.sp), Vleer.text, group)
            MarqueeText(song?.artist ?: "Artist", Type.subtextRegular.copy(fontSize = 15.sp), Vleer.text, group)
        }
        Box(
            Modifier.size(36.dp).clip(CircleShape).clickable(enabled = song != null, onClick = Engine.player::toggle),
            contentAlignment = Alignment.Center,
        ) {
            PlayPauseIcon(playing)
        }
        IconTap(R.drawable.ic_next, size = 36.dp) { if (song != null) Engine.player.next() }
    }
}

@Composable
fun MiniPlayer(modifier: Modifier, onBar: (Rect) -> Unit, onCover: (Rect) -> Unit, open: () -> Unit) {
    val playback by Engine.player.playback.collectAsState()
    val song = playback.song
    val scope = rememberCoroutineScope()
    val offset = remember { Animatable(0f) }
    val expand by rememberUpdatedState(open)
    Box(
        modifier.padding(start = 12.dp, end = 12.dp, bottom = 6.dp)
            .onGloballyPositioned { onBar(it.boundsInRoot()) }
            .pointerInput(song != null) {
                var total = Offset.Zero
                detectDragGestures(
                    onDragStart = { total = Offset.Zero },
                    onDragEnd = {
                        val threshold = 72.dp.toPx()
                        if (abs(total.x) > abs(total.y)) {
                            if (song != null && total.x < -threshold) Engine.player.next()
                            if (song != null && total.x > threshold) Engine.player.previous()
                        } else if (total.y < -threshold / 2) {
                            expand()
                        }
                        scope.launch { offset.animateTo(0f) }
                    },
                    onDragCancel = { scope.launch { offset.animateTo(0f) } },
                ) { change, amount ->
                    change.consume()
                    total += amount
                    if (abs(total.x) > abs(total.y)) scope.launch { offset.snapTo(total.x) }
                }
            }
            .graphicsLayer { translationX = offset.value * 0.4f }
            .shadow(10.dp, CircleShape)
            .clip(CircleShape)
            .background(Vleer.element)
            .clickable(onClick = open),
    ) {
        MiniContent(song, playback.playing) {
            Box(Modifier.size(32.dp).onGloballyPositioned { onCover(it.boundsInRoot()) }) {
                Cover(song?.imageId, Modifier.fillMaxSize())
            }
        }
    }
}

private fun describe(info: AudioInfo) = listOfNotNull(
    when (info.origin) {
        AudioOrigin.LOCAL -> "Local file"
        AudioOrigin.DOWNLOADED -> "Downloaded"
        AudioOrigin.STREAMING -> "Streaming"
    },
    info.format?.takeIf { it.isNotEmpty() }?.uppercase(),
    info.bitrate?.takeIf { it > 0 }?.let { "$it kbps" },
    "transcoded".takeIf { info.transcoded },
).joinToString(" · ")

private fun AudioOrigin.icon() = when (this) {
    AudioOrigin.LOCAL -> R.drawable.ic_local
    AudioOrigin.DOWNLOADED -> R.drawable.ic_downloaded
    AudioOrigin.STREAMING -> R.drawable.ic_remote
}

private class Sizes(
    val width: Float,
    val height: Float,
    val top: Float,
    val margin: Float,
    val cover: Float,
    val flex: Dp,
    val title: Dp,
    val info: Dp,
    val status: Dp,
    val row: Float,
)

private fun sizes(width: Float, height: Float, status: Int, navigation: Int, density: Density): Sizes = with(density) {
    val margin = 32.dp.toPx()
    val top = status + (8 + 24 + 16).dp.toPx()
    val title = max(52.dp.toPx(), 49.sp.toPx() + 4.dp.toPx())
    val info = 18.sp.toPx()
    val fixed = title + info + (28 + 8 + 40 + 20 + 24).dp.toPx()
    val available = height - top - navigation - Vleer.section.toPx()
    val cover = min(width - margin * 2, available - fixed - titleGap.toPx() * 2 - Vleer.gapSmall.toPx() * 3).coerceAtLeast(96.dp.toPx())
    val flex = ((available - cover - fixed - titleGap.toPx() * 2) / 3).coerceAtLeast(0f)
    Sizes(width, height, top, margin, cover, flex.toDp(), title.toDp(), info.toDp(), status.toDp(), Vleer.rowArt.toPx())
}

@Composable
fun PlayerSheet(
    open: Boolean,
    mounted: MutableState<Boolean>,
    bar: Rect,
    miniCover: Rect,
    navigate: (Array<out String>) -> Unit,
    close: () -> Unit,
) {
    val progress = remember { Animatable(if (open) 1f else 0f) }
    var closing by remember { mutableStateOf(false) }
    var drag by remember { mutableFloatStateOf(0f) }
    var panel by rememberSaveable { mutableIntStateOf(COVER) }
    var root by remember { mutableStateOf<LayoutCoordinates?>(null) }
    val floating = remember { mutableStateOf<Floating?>(null) }

    LaunchedEffect(open) {
        if (open) {
            closing = false
            mounted.value = true
            coroutineScope {
                launch { animate(drag, 0f, animationSpec = sizeSpring<Float>()) { value, _ -> drag = value } }
                launch { progress.animateTo(1f, sizeSpring(0.001f)) }
            }
        } else if (mounted.value) {
            closing = true
            coroutineScope {
                launch { progress.animateTo(0f, sizeSpring(0.001f)) }
                launch { animate(drag, 0f, animationSpec = sizeSpring<Float>()) { value, _ -> drag = value } }
            }
            mounted.value = false
            closing = false
        }
    }
    if (!mounted.value) return
    BackHandler(open, close)

    val playback by Engine.player.playback.collectAsState()
    val song = playback.song
    val density = LocalDensity.current
    val status = WindowInsets.statusBars.getTop(density)
    val system = WindowInsets.navigationBars.getBottom(density)
    val scope = rememberCoroutineScope()
    val queueTop = remember { mutableStateOf({ true }) }
    val amount = animateFloatAsState(if (panel == COVER) 0f else 1f, tween(500, easing = Ease), label = "panel")
    val rest = animateFloatAsState(
        if (playback.playing || panel != COVER) 0f else 0.14f,
        spring(0.45f, 130f, 0.001f),
        label = "rest",
    )

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val sizes = sizes(constraints.maxWidth.toFloat(), constraints.maxHeight.toFloat(), status, system, density)

        fun frame(): Rect {
            val p = progress.value
            val left = lerp(bar.left, 0f, p)
            val top = lerp(bar.top, drag, p)
            return Rect(left, top, left + lerp(bar.width, sizes.width, p), top + lerp(bar.height, sizes.height, p))
        }

        fun release(velocity: Float) {
            val threshold = with(density) { 120.dp.toPx() }
            if (drag > threshold || velocity > threshold * 8) {
                close()
            } else {
                scope.launch { animate(drag, 0f, animationSpec = sizeSpring<Float>()) { value, _ -> drag = value } }
            }
        }

        val connection = remember {
            object : NestedScrollConnection {
                private fun pull(amount: Float): Offset {
                    val next = (drag + amount).coerceAtLeast(0f)
                    val used = next - drag
                    drag = next
                    return Offset(0f, used)
                }

                override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                    if (source != NestedScrollSource.UserInput) return Offset.Zero
                    if (drag > 0f && available.y < 0f) return pull(available.y)
                    if (panel == QUEUE && available.y > 0f && queueTop.value()) return pull(available.y)
                    return Offset.Zero
                }

                override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset =
                    if (source == NestedScrollSource.UserInput && available.y > 0f) pull(available.y) else Offset.Zero

                override suspend fun onPreFling(available: Velocity): Velocity {
                    if (drag <= 0f) return Velocity.Zero
                    release(available.y)
                    return available
                }
            }
        }

        Box(
            Modifier.fillMaxSize().onGloballyPositioned { root = it }.graphicsLayer {
                val p = progress.value
                val rect = frame()
                val round = CornerRadius(lerp(bar.height / 2, 40.dp.toPx(), p))
                val bottom = CornerRadius(round.x * (1f - ramp(p, 0.9f, 1f)))
                clip = true
                shape = GenericShape { _, _ -> addRoundRect(RoundRect(rect, round, round, bottom, bottom)) }
            }.drawBehind {
                val p = progress.value
                val solid = if (closing) ramp(p, 0.5f, 0.95f) else ramp(p, 0.4f, 0.95f)
                drawRect(Vleer.element)
                drawRect(Vleer.background, alpha = solid)
            },
        ) {
            Box(
                Modifier.size(with(density) { bar.width.toDp() }, with(density) { bar.height.toDp() }).graphicsLayer {
                    val p = progress.value
                    val rect = frame()
                    translationX = if (closing) bar.left else rect.left
                    translationY = rect.top
                    alpha = 1f - if (closing) ramp(p, 0.88f, 1f) else ramp(p, 0.1f, 0.8f)
                },
            ) {
                if (progress.value < 0.99f) {
                    MiniContent(song, playback.playing) { Spacer(Modifier.size(32.dp)) }
                }
            }
            Box(
                Modifier.fillMaxSize().nestedScroll(connection).pointerInput(Unit) {
                    val tracker = VelocityTracker()
                    detectVerticalDragGestures(
                        onDragStart = { tracker.resetTracking() },
                        onDragEnd = { release(tracker.calculateVelocity().y) },
                        onDragCancel = { release(0f) },
                    ) { change, delta ->
                        change.consume()
                        tracker.addPosition(change.uptimeMillis, change.position)
                        drag = (drag + delta).coerceAtLeast(0f)
                    }
                },
            ) {
                Box(
                    Modifier.fillMaxSize().graphicsLayer {
                        val p = progress.value
                        val rect = frame()
                        translationX = rect.left
                        translationY = rect.top
                        alpha = if (closing) ramp(p, 0.85f, 1f) else ramp(p, 0.3f, 0.8f)
                    },
                ) {
                    CompositionLocalProvider(LocalIndication provides Dim) {
                        NowPlaying(sizes, panel, amount, queueTop, floating, { root }, { panel = it }, navigate, close)
                    }
                }
            }
            Box(
                Modifier.size(with(density) { sizes.cover.toDp() }).graphicsLayer {
                    val p = progress.value
                    val a = amount.value
                    val target = lerp(sizes.cover, sizes.row, a)
                    val targetX = lerp((sizes.width - sizes.cover) / 2, sizes.margin, a)
                    val side = lerp(miniCover.width, target, p)
                    val x = lerp(miniCover.left, targetX, p)
                    val y = if (closing) {
                        lerp(miniCover.center.y, drag + sizes.top + target / 2, p) - side / 2
                    } else {
                        lerp(bar.top, drag, p) + lerp(miniCover.top - bar.top, sizes.top, p)
                    }
                    val shown = (side * (1f - rest.value * p)).coerceAtLeast(1f)
                    val inset = (side - shown) / 2
                    transformOrigin = TransformOrigin(0f, 0f)
                    scaleX = shown / sizes.cover
                    scaleY = shown / sizes.cover
                    translationX = x + inset
                    translationY = y + inset
                },
            ) {
                Cover(song?.imageId, Modifier.fillMaxSize(), large = true)
            }
            FloatingRow(floating)
        }
    }
}

@Composable
private fun NowPlaying(
    sizes: Sizes,
    panel: Int,
    amount: State<Float>,
    queueTop: MutableState<() -> Boolean>,
    floating: MutableState<Floating?>,
    screen: () -> LayoutCoordinates?,
    select: (Int) -> Unit,
    open: (Array<out String>) -> Unit,
    close: () -> Unit,
) {
    val playback by Engine.player.playback.collectAsState()
    val appearance by Engine.appearance.collectAsState()
    val song = playback.song
    val queue = animateFloatAsState(if (panel == QUEUE) 1f else 0f, tween(500, easing = Ease), label = "queue")
    val lyrics = animateFloatAsState(if (panel == LYRICS) 1f else 0f, tween(500, easing = Ease), label = "lyrics")
    val queued by remember { derivedStateOf { queue.value > 0f } }
    val sung by remember { derivedStateOf { lyrics.value > 0f } }
    val cover = with(LocalDensity.current) { sizes.cover.toDp() }

    fun Modifier.panel(shown: State<Float>, gap: Dp) = padding(top = Vleer.rowArt + gap).graphicsLayer {
        alpha = shown.value
        translationY = (1f - shown.value) * 180.dp.toPx()
    }

    Box(Modifier.fillMaxSize()) {
        if (appearance.spectrum) {
            SpectrumBars(Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(180.dp))
        }
        Column(Modifier.fillMaxSize().padding(horizontal = 32.dp)) {
            Spacer(Modifier.height(sizes.status + 8.dp))
            Box(Modifier.fillMaxWidth().height(24.dp).clickable(onClick = close), contentAlignment = Alignment.Center) {
                Box(
                    Modifier.width(56.dp).height(4.dp).clip(CircleShape)
                        .background(Vleer.textSecondary.copy(alpha = 0.8f)),
                )
            }
            Spacer(Modifier.height(16.dp))
            Box(
                Modifier.fillMaxWidth().height(cover + titleGap + sizes.title + titleGap).drawWithContent {
                    val side = 32.dp.toPx()
                    clipRect(-side, 0f, size.width + side, size.height) { this@drawWithContent.drawContent() }
                },
            ) {
                if (queued || panel == QUEUE) {
                    QueuePanel(Modifier.fillMaxSize().panel(queue, Vleer.gap), queueTop, floating, screen)
                }
                if (sung || panel == LYRICS) {
                    LyricsPanel(Modifier.bleed(32.dp).fillMaxSize().panel(lyrics, 0.dp))
                }
                TitleRow(
                    song,
                    playback.favorite,
                    amount,
                    open,
                    Modifier.layout { measurable, constraints ->
                        val a = amount.value
                        val start = lerp(0f, sizes.row + Vleer.gap.toPx(), a).roundToInt()
                        val height = lerp(sizes.title.toPx(), sizes.row, a).roundToInt()
                        val y = lerp(sizes.cover + titleGap.toPx(), 0f, a).roundToInt()
                        val width = constraints.maxWidth - start
                        val placeable = measurable.measure(Constraints.fixed(width, height))
                        layout(constraints.maxWidth, height) { placeable.place(start, y) }
                    },
                )
            }
            ProgressBar(playback.position, playback.duration, song != null && !playback.loading) {
                Engine.player.seek(it)
            }
            Row(
                Modifier.fillMaxWidth().padding(top = Vleer.gapSmall).height(sizes.info),
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val failure = playback.failure
                val info = playback.info
                if (failure != null) {
                    Line(failure, Vleer.warning, Type.subtext)
                } else if (info != null) {
                    VIcon(info.origin.icon(), Vleer.textSecondary, 14.dp)
                    Line(describe(info), Vleer.textSecondary, Type.subtext)
                }
            }
            Spacer(Modifier.height(sizes.flex))
            Row(
                Modifier.fillMaxWidth().height(40.dp).wrapContentHeight(unbounded = true),
                horizontalArrangement = Arrangement.spacedBy(Vleer.section, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                IconTap(R.drawable.ic_previous, size = 48.dp) { if (song != null) Engine.player.previous() }
                Box(
                    Modifier.requiredSize(64.dp).clip(CircleShape).clickable(enabled = song != null, onClick = Engine.player::toggle),
                    contentAlignment = Alignment.Center,
                ) {
                    PlayPauseIcon(playback.playing, 40.dp)
                }
                IconTap(R.drawable.ic_next, size = 48.dp) { if (song != null) Engine.player.next() }
            }
            Spacer(Modifier.height(sizes.flex))
            Box(Modifier.height(20.dp).wrapContentHeight(unbounded = true)) { Volume() }
            Spacer(Modifier.height(sizes.flex))
            Row(Modifier.fillMaxWidth().height(24.dp)) {
                listOf(LYRICS to R.drawable.ic_lyrics, QUEUE to R.drawable.ic_queue).forEach { (kind, icon) ->
                    Box(
                        Modifier.weight(1f).requiredHeight(48.dp).clip(CircleShape)
                            .clickable { select(if (panel == kind) COVER else kind) },
                        contentAlignment = Alignment.Center,
                    ) {
                        AnimatedIcon(icon, if (panel == kind) Vleer.accent else Vleer.textSecondary)
                    }
                }
            }
        }
    }
}

private fun Modifier.bleed(amount: Dp) = layout { measurable, constraints ->
    val extra = amount.roundToPx() * 2
    val placeable = measurable.measure(
        constraints.copy(minWidth = constraints.maxWidth + extra, maxWidth = constraints.maxWidth + extra),
    )
    layout(constraints.maxWidth, placeable.height) { placeable.place(-extra / 2, 0) }
}

@Composable
private fun TitleRow(
    song: SongInfo?,
    favorite: Boolean,
    amount: State<Float>,
    open: (Array<out String>) -> Unit,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    val group = remember { MarqueeGroup() }
    val artists = song?.artist.orEmpty().split(", ").filter { it.isNotEmpty() }
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f).padding(end = Vleer.gapSmall)) {
            Column(
                Modifier.fillMaxWidth()
                    .graphicsLayer {
                        transformOrigin = TransformOrigin(0f, 0.5f)
                        scaleX = 1f - 0.14f * amount.value
                        scaleY = scaleX
                    }
                    .clickable(enabled = song != null) { menu = true },
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                MarqueeText(song?.title ?: "Not Playing", Type.sectionTitle, Vleer.text, group)
                val artist = song?.artist ?: "Artist"
                if (artist.isNotEmpty()) MarqueeText(artist, Type.body, Vleer.textSecondary, group)
            }
            DropdownMenu(menu, { menu = false }, Modifier.flush(), containerColor = Vleer.element) {
                artists.forEach { name ->
                    DropdownMenuItem(
                        text = { Text("Go to $name", style = Type.body) },
                        leadingIcon = { VIcon(R.drawable.ic_artist) },
                        onClick = {
                            menu = false
                            scope.launch {
                                val artist = withContext(Dispatchers.IO) { Engine.core.artistByName(name) }
                                if (artist != null) open(arrayOf("artist", artist.id, artist.name))
                            }
                        },
                    )
                }
                song?.albumId?.let { album ->
                    DropdownMenuItem(
                        text = { Text("Go to Album", style = Type.body) },
                        leadingIcon = { VIcon(R.drawable.ic_album) },
                        onClick = {
                            menu = false
                            open(arrayOf("album", album))
                        },
                    )
                }
            }
        }
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(enabled = song != null) { Engine.player.toggleFavorite() },
            contentAlignment = Alignment.Center,
        ) {
            AnimatedIcon(R.drawable.ic_favorite, if (favorite) Vleer.accent else Vleer.textSecondary)
        }
        IconTap(R.drawable.ic_dots, Vleer.textSecondary, Modifier.offset(x = 10.dp)) {
            song?.let { Ui.menu = Target.Song(it) }
        }
    }
}

@Composable
private fun Volume() {
    val context = LocalContext.current
    val audio = remember { context.getSystemService(AudioManager::class.java) }
    val maximum = remember { audio.getStreamMaxVolume(AudioManager.STREAM_MUSIC).coerceAtLeast(1) }
    fun level() = audio.getStreamVolume(AudioManager.STREAM_MUSIC).toFloat() / maximum
    var volume by remember { mutableFloatStateOf(level()) }
    DisposableEffect(Unit) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if ((volume * maximum).roundToInt() != audio.getStreamVolume(AudioManager.STREAM_MUSIC)) {
                    volume = level()
                }
            }
        }
        val filter = IntentFilter("android.media.VOLUME_CHANGED_ACTION")
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_NOT_EXPORTED)
        } else {
            context.registerReceiver(receiver, filter)
        }
        onDispose { context.unregisterReceiver(receiver) }
    }
    Row(horizontalArrangement = Arrangement.spacedBy(Vleer.gap), verticalAlignment = Alignment.CenterVertically) {
        VIcon(R.drawable.ic_volume_1, Vleer.textSecondary)
        DashedSlider(
            volume,
            {
                volume = it
                audio.setStreamVolume(AudioManager.STREAM_MUSIC, (it * maximum).roundToInt(), 0)
            },
            Modifier.weight(1f),
        )
        VIcon(R.drawable.ic_volume_4, Vleer.textSecondary)
    }
}

@Composable
private fun SpectrumBars(modifier: Modifier) {
    val appearance by Engine.appearance.collectAsState()
    val playback by Engine.player.playback.collectAsState()
    val spectrum = remember { Spectrum() }
    var frame by remember { mutableLongStateOf(0L) }
    LaunchedEffect(playback.playing) {
        var until = Long.MAX_VALUE
        while (true) {
            val running = withFrameNanos {
                frame = it
                if (!playback.playing && until == Long.MAX_VALUE) until = it + 2_000_000_000L
                it < until
            }
            if (!running) break
        }
    }
    Canvas(modifier) {
        val count = (size.width / 6.dp.toPx()).toInt().coerceIn(16, 512)
        spectrum.step(count, appearance.fftSize.toInt(), appearance.emphasizeBeats, playback.playing, frame)
        val stride = size.width / count
        val width = max(stride - 2.dp.toPx(), 1f)
        val cap = 2.dp.toPx()
        fun soft(level: Float) = if (level > 0.6f) 0.6f + 0.4f * (1 - exp(-(level - 0.6f) / 0.4f)) else level
        for (index in 0 until count) {
            val x = index * stride
            if (spectrum.levels[index] > 0.002f) {
                val height = soft(spectrum.levels[index]) * 0.94f * size.height
                drawRect(Vleer.textMuted, Offset(x, size.height - height), Size(width, height))
            }
            if (appearance.peakCaps && spectrum.holds[index] > 0.002f) {
                val bottom = minOf(soft(spectrum.holds[index]) * 0.94f * size.height, size.height - cap)
                drawRect(Vleer.textMuted.copy(alpha = 0.6f), Offset(x, size.height - bottom - cap), Size(width, cap))
            }
        }
    }
}

private class Queued(val key: Int, val song: SongInfo)

private data class Floating(
    val key: Int,
    val song: SongInfo,
    val current: Boolean,
    val left: Float,
    val top: Float,
    val width: Int,
    val lifted: Boolean,
)

@Composable
private fun QueueContent(song: SongInfo, current: Boolean, modifier: Modifier = Modifier) {
    Row(
        modifier,
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(Vleer.rowArt)) {
            Cover(song.imageId, Modifier.fillMaxSize())
            if (current) PlayingBars()
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Line(song.title)
            Line(song.artist, Vleer.textSecondary, Type.subtext)
        }
    }
}

@Composable
private fun FloatingRow(floating: State<Floating?>) {
    val shown by remember { derivedStateOf { floating.value != null } }
    if (!shown) return
    val held = floating.value ?: return
    val raised = remember { Animatable(0f) }
    LaunchedEffect(held.lifted) { raised.animateTo(if (held.lifted) 1f else 0f, spring(0.65f, 440f)) }
    Row(
        Modifier.width(with(LocalDensity.current) { held.width.toDp() })
            .height(48.dp)
            .graphicsLayer {
                translationX = held.left
                translationY = held.top
                scaleX = 1f + 0.04f * raised.value
                scaleY = scaleX
                shadowElevation = 14.dp.toPx() * raised.value.coerceAtLeast(0f)
            }
            .background(Vleer.element.copy(alpha = raised.value.coerceIn(0f, 1f))),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        QueueContent(held.song, held.current, Modifier.weight(1f))
        Grip(Modifier)
    }
}

@Composable
private fun QueuePanel(
    modifier: Modifier,
    top: MutableState<() -> Boolean>,
    floating: MutableState<Floating?>,
    screen: () -> LayoutCoordinates?,
) {
    val snapshot = Store.watch { Store.queue() }
    val items = remember {
        mutableStateListOf<Queued>().apply {
            snapshot?.items?.forEachIndexed { index, song -> add(Queued(index + 1, song)) }
        }
    }
    var current by remember { mutableIntStateOf(snapshot?.currentIndex?.toInt() ?: -1) }
    var dragging by remember { mutableStateOf<Int?>(null) }
    var finger by remember { mutableFloatStateOf(0f) }
    var grab by remember { mutableFloatStateOf(0f) }
    var origin by remember { mutableIntStateOf(0) }
    var area by remember { mutableStateOf<LayoutCoordinates?>(null) }
    var hover by remember { mutableIntStateOf(0) }
    val held by remember { derivedStateOf { floating.value != null } }
    var positioned by remember { mutableStateOf(current >= 0) }
    var playing by remember { mutableStateOf(items.getOrNull(current)?.key) }
    val state = rememberLazyListState(current.coerceAtLeast(0))
    val scope = rememberCoroutineScope()
    val haptic = LocalHapticFeedback.current
    val density = LocalDensity.current

    top.value = {
        val first = current.coerceAtLeast(0)
        state.firstVisibleItemIndex < first ||
            state.firstVisibleItemIndex == first && state.firstVisibleItemScrollOffset == 0
    }

    LaunchedEffect(state.isScrollInProgress) {
        if (state.isScrollInProgress || dragging != null) return@LaunchedEffect
        if (state.canScrollForward && state.firstVisibleItemIndex < current) state.animateScrollToItem(current)
    }

    LaunchedEffect(snapshot) {
        val queue = snapshot ?: return@LaunchedEffect
        if (dragging != null) return@LaunchedEffect
        if (items.map { it.song.id } != queue.items.map { it.id }) {
            val spare = items.groupBy { it.song.id }.mapValues { it.value.toMutableList() }
            var next = (items.maxOfOrNull { it.key } ?: 0) + 1
            val fresh = queue.items.map { Queued(spare[it.id]?.removeFirstOrNull()?.key ?: next++, it) }
            items.clear()
            items.addAll(fresh)
        }
        current = queue.currentIndex?.toInt() ?: -1
        val now = items.getOrNull(current)?.key
        if (current >= 0 && (!positioned || now != playing)) {
            delay(16)
            if (positioned) state.animateScrollToItem(current) else state.scrollToItem(current)
            positioned = true
        }
        playing = now
    }

    fun place(y: Float): Offset? {
        val root = screen() ?: return null
        val list = area?.takeIf { it.isAttached } ?: return null
        return root.localPositionOf(list, Offset(0f, y))
    }

    fun update() {
        if (dragging == null) return
        val info = state.layoutInfo
        val first = info.visibleItemsInfo.firstOrNull() ?: return
        val pitch = first.size + info.mainAxisItemSpacing
        val center = (finger - grab + first.size / 2f + info.viewportStartOffset)
            .coerceIn(info.viewportStartOffset.toFloat(), info.viewportEndOffset.toFloat())
        val target = (first.index + floor((center - first.offset) / pitch).toInt()).coerceIn(0, items.lastIndex)
        if (target != hover) {
            hover = target
            haptic.performHapticFeedback(HapticFeedbackType.SegmentTick)
        }
        val root = screen() ?: return
        val position = place(finger - grab) ?: return
        floating.value = floating.value?.copy(
            top = position.y.coerceIn(0f, (root.size.height - first.size).toFloat().coerceAtLeast(0f)),
        )
    }

    fun finish() {
        if (dragging == null) return
        val target = hover
        val from = origin
        val info = state.layoutInfo
        dragging = null
        haptic.performHapticFeedback(HapticFeedbackType.GestureEnd)
        if (target != from) {
            state.requestScrollToItem(state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset)
            items.add(target, items.removeAt(from))
            current = when {
                current == from -> target
                current in (from + 1)..target -> current - 1
                current in target..<from -> current + 1
                else -> current
            }
            Engine.perform { moveInQueue(from.toUInt(), target.toUInt()) }
        }
        val slot = info.visibleItemsInfo.firstOrNull { it.index == target }
            ?.let { place((it.offset - info.viewportStartOffset).toFloat()) }
        scope.launch {
            floating.value = floating.value?.copy(lifted = false)
            val held = floating.value
            if (held != null && slot != null) {
                animate(held.top, slot.y, animationSpec = tween(240, easing = Ease)) { value, _ ->
                    floating.value = floating.value?.copy(top = value)
                }
            }
            if (dragging == null) floating.value = null
        }
    }

    LaunchedEffect(dragging) {
        if (dragging == null) return@LaunchedEffect
        val zone = with(density) { 96.dp.toPx() }
        val speed = with(density) { 600.dp.toPx() }
        var last = withFrameNanos { it }
        var held = 0f
        var velocity = 0f
        while (true) {
            val now = withFrameNanos { it }
            val seconds = (now - last) / 1_000_000_000f
            last = now
            val height = area?.size?.height ?: continue
            val depth = when {
                finger < zone -> -(zone - finger) / zone
                finger > height - zone -> (finger - (height - zone)) / zone
                else -> 0f
            }.coerceIn(-2f, 2f)
            held = if (abs(depth) > 0.5f) held + seconds else 0f
            val target = depth * abs(depth) * speed * (1f + (held / 1.5f).coerceAtMost(1.5f))
            velocity += (target - velocity) * (seconds * 8f).coerceAtMost(1f)
            if (abs(velocity) > 1f) {
                state.scrollBy(velocity * seconds)
                update()
            }
        }
    }

    DisposableEffect(Unit) { onDispose { floating.value = null } }

    Column(modifier) {
        Row(horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
            val shuffle = snapshot?.shuffle == true
            val repeat = snapshot?.repeat ?: RepeatMode.OFF
            CircleButton(
                R.drawable.ic_shuffle,
                tint = if (shuffle) Vleer.accent else Vleer.text,
                width = 52.dp,
            ) { Engine.perform { setShuffle(!shuffle) } }
            CircleButton(
                if (repeat == RepeatMode.ONE) R.drawable.ic_replay_1 else R.drawable.ic_replay,
                tint = if (repeat == RepeatMode.OFF) Vleer.text else Vleer.accent,
                width = 52.dp,
            ) { Engine.perform { cycleRepeat() } }
            Spacer(Modifier.weight(1f))
            CircleButton(R.drawable.ic_plus, Modifier.alpha(if (items.isEmpty()) 0.4f else 1f), width = 52.dp) {
                if (items.isNotEmpty()) Ui.prompt = Prompt.SaveQueue
            }
            CircleButton(R.drawable.ic_eraser, Modifier.alpha(if (items.size < 2) 0.4f else 1f), width = 52.dp) {
                if (items.size >= 2) Engine.perform { queueClearUpcoming() }
            }
        }
        if (items.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Line("Queue is empty", Vleer.textSecondary, Type.subtext)
            }
        }
        Box(
            Modifier.fillMaxSize().onGloballyPositioned { area = it }.pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
                    if (down.position.x < size.width - 44.dp.toPx()) return@awaitEachGesture
                    val info = state.layoutInfo
                    val y = down.position.y + info.viewportStartOffset
                    val hit = info.visibleItemsInfo.firstOrNull { y >= it.offset && y < it.offset + it.size }
                        ?: return@awaitEachGesture
                    val item = items.getOrNull(hit.index) ?: return@awaitEachGesture
                    down.consume()
                    grab = y - hit.offset
                    finger = down.position.y
                    origin = hit.index
                    hover = hit.index
                    val position = place(finger - grab) ?: return@awaitEachGesture
                    floating.value = Floating(item.key, item.song, hit.index == current, position.x, position.y, size.width, true)
                    dragging = item.key
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    try {
                        while (true) {
                            val change = awaitPointerEvent(PointerEventPass.Initial).changes
                                .firstOrNull { it.id == down.id } ?: break
                            change.consume()
                            if (!change.pressed) break
                            finger = change.position.y
                            update()
                        }
                    } finally {
                        finish()
                    }
                }
            },
        ) {
            LazyColumn(
                Modifier.fillMaxSize().fadingEdges(Vleer.gap, Vleer.gap),
                state = state,
                contentPadding = PaddingValues(vertical = Vleer.gap),
                verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
            ) {
                itemsIndexed(items, key = { _, item -> item.key }) { index, item ->
                    val shift = animateFloatAsState(
                        when {
                            dragging == null -> 0f
                            index in (origin + 1)..hover -> -1f
                            index in hover..<origin -> 1f
                            else -> 0f
                        },
                        if (dragging == null) snap() else spring(stiffness = Spring.StiffnessMediumLow),
                        label = "shift",
                    )
                    Row(
                        (if (held) Modifier else Modifier.animateItem())
                            .graphicsLayer {
                                alpha = if (floating.value?.key == item.key) 0f else 1f
                                translationY = if (dragging == null) 0f else shift.value * (48.dp + Vleer.gapSmall).toPx()
                            }
                            .fillMaxWidth()
                            .height(48.dp),
                        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        QueueContent(
                            item.song,
                            index == current,
                            Modifier.weight(1f).combinedClickable(
                                onClick = { Engine.player.jump(items.indexOf(item)) },
                                onLongClick = { Ui.menu = Target.Song(item.song, queueIndex = items.indexOf(item)) },
                            ),
                        )
                        Grip(Modifier)
                    }
                }
            }
        }
    }
}

@Composable
private fun Grip(modifier: Modifier) {
    Canvas(modifier.size(44.dp)) {
        val width = 18.dp.toPx()
        val height = 2.dp.toPx()
        val gap = 4.dp.toPx()
        val top = (size.height - height * 3 - gap * 2) / 2
        for (index in 0 until 3) {
            drawRect(Vleer.textSecondary, Offset((size.width - width) / 2, top + index * (height + gap)), Size(width, height))
        }
    }
}
