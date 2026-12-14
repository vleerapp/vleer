package app.vleerapp.vleer.ui

import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.draw.BlurredEdgeTreatment
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableDoubleStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import uniffi.vleer_ffi.LyricLine
import uniffi.vleer_ffi.LyricWord
import uniffi.vleer_ffi.LyricsInfo
import kotlin.math.abs

private sealed interface Load {
    data object Idle : Load
    data object Loading : Load
    data object Missing : Load
    data class Ready(val lyrics: LyricsInfo) : Load
}

@Composable
private fun Message(text: String, modifier: Modifier) {
    Box(modifier, contentAlignment = Alignment.Center) {
        Line(text, Vleer.textSecondary, Type.subtext)
    }
}

@Composable
fun LyricsPanel(modifier: Modifier) {
    val playback by Engine.player.playback.collectAsState()
    val id = playback.song?.id
    val load = remember(id) {
        mutableStateOf(if (id == null) Load.Idle else Load.Loading)
    }.also { state ->
        LaunchedEffect(id) {
            if (id != null) state.value = Store.lyrics(id).await()?.let { Load.Ready(it) } ?: Load.Missing
        }
    }.value
    val fade = remember(load) { Animatable(0f) }
    LaunchedEffect(load) { fade.animateTo(1f, tween(600, easing = LinearEasing)) }
    val faded = modifier.graphicsLayer { alpha = fade.value }
    when (val current = load) {
        Load.Idle -> Message("No song playing", modifier)
        Load.Loading -> Message("Loading lyrics", modifier)
        Load.Missing -> Message("No lyrics found", modifier)
        is Load.Ready -> when (val lyrics = current.lyrics) {
            LyricsInfo.Instrumental -> Message("Instrumental", modifier)
            is LyricsInfo.Plain -> LazyColumn(
                faded.fadingEdges(16.dp, 160.dp),
                contentPadding = PaddingValues(start = 32.dp, end = 32.dp, top = Vleer.gap, bottom = 160.dp),
            ) {
                items(lyrics.lines) {
                    Text(
                        it.ifEmpty { " " },
                        Modifier.padding(vertical = 3.dp),
                        color = Vleer.text,
                        style = Type.sectionTitle,
                    )
                }
            }

            is LyricsInfo.Synced -> key(id) { Synced(lyrics.lines, faded) }
        }
    }
}

private fun activeLine(lines: List<LyricLine>, position: Double, start: (Int) -> Double): Int {
    var index = lines.lastIndex
    while (index >= 0 && start(index) > position) index--
    if (index < 0) return -1
    return if (lines[index].text.isEmpty() && !lines[index].gap) index - 1 else index
}

private fun lead(lines: List<LyricLine>, index: Int): Double {
    val at = lines[index].at.toDouble()
    val previous = if (index > 0) (lines[index - 1].end ?: lines[index].at).toDouble() else at
    return (at - previous).coerceIn(0.25, 0.6)
}

@Composable
private fun Synced(lines: List<LyricLine>, modifier: Modifier) {
    val position = remember { mutableDoubleStateOf(Engine.player.position()) }
    val active by remember { derivedStateOf { activeLine(lines, position.doubleValue) { lines[it].at.toDouble() } } }
    val led by remember {
        derivedStateOf { activeLine(lines, position.doubleValue) { lines[it].at - lead(lines, it) } }
    }
    var detached by remember { mutableStateOf(false) }
    var previous by remember { mutableIntStateOf(active) }
    var quick by remember { mutableStateOf(false) }
    val state = rememberLazyListState(active.coerceAtLeast(0))

    LaunchedEffect(Unit) {
        while (true) {
            withFrameNanos { position.doubleValue = Engine.player.position() }
        }
    }
    LaunchedEffect(state) {
        state.interactionSource.interactions.collectLatest {
            if (it is DragInteraction.Start) detached = true
            if (it is DragInteraction.Stop || it is DragInteraction.Cancel) {
                delay(3000)
                detached = false
            }
        }
    }
    LaunchedEffect(active) {
        quick = abs(active - previous) > 1
        previous = active
    }
    LaunchedEffect(active, detached) {
        if (detached || active < 0) return@LaunchedEffect
        val item = state.layoutInfo.visibleItemsInfo.firstOrNull { it.index == active }
        if (item == null) {
            state.animateScrollToItem(active)
        } else {
            state.animateScrollBy(item.offset.toFloat(), tween(if (quick) 250 else 500, easing = FastOutSlowInEasing))
        }
    }

    BoxWithConstraints(modifier.fadingEdges(16.dp, 160.dp)) {
        LazyColumn(
            state = state,
            contentPadding = PaddingValues(
                start = 32.dp,
                end = 32.dp,
                top = 72.dp,
                bottom = (maxHeight - 72.dp).coerceAtLeast(0.dp),
            ),
        ) {
            itemsIndexed(lines) { index, line ->
                if (line.text.isEmpty() && !line.gap) {
                    Spacer(Modifier.height(18.dp))
                    return@itemsIndexed
                }
                val sung = index == active || index == led
                val distance = abs(index - if (active < 0) index else active)
                val hidden = !detached && distance > 6
                val spec = tween<Float>(if (quick) 200 else if (sung) 600 else 400, easing = LinearEasing)
                val opacity by animateFloatAsState(
                    when {
                        sung -> 1f
                        hidden -> 0f
                        active < 0 -> 0.5f
                        else -> (0.38f - 0.11f * (distance - 1)).coerceAtLeast(0.08f)
                    },
                    spec,
                    label = "opacity",
                )
                val blur by animateFloatAsState(
                    if (detached || sung || hidden) 0f else minOf(distance, 4) * 1.8f,
                    spec,
                    label = "blur",
                )
                Box(
                    Modifier.fillMaxWidth()
                        .clickable {
                            detached = false
                            Engine.player.seek(line.at + 0.01)
                        }
                        .blur(blur.dp, BlurredEdgeTreatment.Unbounded)
                        .graphicsLayer { alpha = opacity },
                ) {
                    if (line.text.isEmpty()) {
                        val end = lines.getOrNull(index + 1)?.at?.toDouble() ?: line.at.toDouble()
                        GapDots(line.at.toDouble(), end, position)
                    } else {
                        Column(
                            Modifier.padding(vertical = 14.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            val end = line.end?.toDouble() ?: lines.getOrNull(index + 1)?.at?.toDouble()
                                ?: (line.words.lastOrNull()?.at?.plus(1f) ?: line.at).toDouble()
                            if (sung && line.words.isNotEmpty()) {
                                Sweep(line.words, end, position, false)
                            } else {
                                Text(line.text, color = Vleer.text, style = Type.pageTitle)
                            }
                            if (line.background.isNotEmpty()) {
                                if (sung) {
                                    Sweep(line.background, end, position, true)
                                } else {
                                    Text(
                                        line.background.joinToString("") { it.text },
                                        color = Vleer.textSecondary,
                                        style = Type.body,
                                    )
                                }
                            }
                            line.secondary?.let {
                                Text(it, color = Vleer.text.copy(alpha = 0.7f), style = Type.body)
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun wordRects(layout: TextLayoutResult, words: List<LyricWord>): List<List<Rect>> {
    var start = 0
    val length = layout.layoutInput.text.length
    return words.map { word ->
        val end = minOf(start + word.text.length, length)
        val rects = mutableMapOf<Int, Rect>()
        for (index in start until end) {
            val line = layout.getLineForOffset(index)
            val box = layout.getBoundingBox(index)
            val known = rects[line]
            rects[line] = if (known == null) {
                box
            } else {
                Rect(minOf(known.left, box.left), minOf(known.top, box.top), maxOf(known.right, box.right), maxOf(known.bottom, box.bottom))
            }
        }
        start = end
        rects.values.toList()
    }
}

@Composable
private fun Sweep(words: List<LyricWord>, lineEnd: Double, position: State<Double>, background: Boolean) {
    var rects by remember(words) { mutableStateOf<List<List<Rect>>>(emptyList()) }
    val dim = remember { Paint() }
    val level = remember { Animatable(1f) }
    LaunchedEffect(Unit) { level.animateTo(0.5f, tween(600, easing = LinearEasing)) }
    val layer = remember { Paint() }
    Text(
        words.joinToString("") { it.text },
        Modifier.drawWithContent {
            dim.alpha = level.value
            drawIntoCanvas {
                it.saveLayer(Rect(Offset.Zero, size), dim)
                drawContent()
                it.restore()
            }
            val now = position.value
            rects.forEachIndexed { index, boxes ->
                val word = words[index]
                val end = words.getOrNull(index + 1)?.at?.toDouble() ?: maxOf(lineEnd, word.at + 0.4)
                val progress = ((now - word.at) / maxOf(end - word.at, 0.001)).coerceIn(0.0, 1.0)
                val total = boxes.sumOf { it.width.toDouble() }.toFloat()
                val edge = progress.toFloat() * 1.35f * total
                var before = 0f
                boxes.forEach { box ->
                    val end = box.left + edge - before
                    val solid = end - 0.35f * total
                    before += box.width
                    if (progress <= 0.0 || end <= box.left) return@forEach
                    if (solid >= box.right) {
                        clipRect(box.left, box.top, box.right, box.bottom) { this@drawWithContent.drawContent() }
                        return@forEach
                    }
                    drawIntoCanvas { it.saveLayer(box, layer) }
                    clipRect(box.left, box.top, box.right, box.bottom) { this@drawWithContent.drawContent() }
                    drawRect(
                        Brush.horizontalGradient(listOf(Color.Black, Color.Transparent), solid, end),
                        box.topLeft,
                        box.size,
                        blendMode = BlendMode.DstIn,
                    )
                    drawIntoCanvas { it.restore() }
                }
            }
        },
        color = if (background) Vleer.textSecondary else Vleer.text,
        style = if (background) Type.body else Type.pageTitle,
        onTextLayout = { rects = wordRects(it, words) },
    )
}

@Composable
private fun GapDots(start: Double, end: Double, position: State<Double>) {
    Canvas(Modifier.padding(vertical = 8.dp).width(52.dp).height(26.dp).fillMaxSize()) {
        val progress = ((position.value - start) / maxOf(end - start, 0.001)).coerceIn(0.0, 1.0).toFloat()
        val radius = 6.dp.toPx()
        for (dot in 0 until 3) {
            val lit = (progress * 3 - dot).coerceIn(0f, 1f)
            drawCircle(
                Vleer.text.copy(alpha = 0.25f + 0.75f * lit),
                radius,
                Offset(radius + dot * (radius * 2 + 8.dp.toPx()), size.height / 2),
            )
        }
    }
}
