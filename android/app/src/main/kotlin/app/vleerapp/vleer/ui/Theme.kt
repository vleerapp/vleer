package app.vleerapp.vleer.ui

import androidx.compose.foundation.IndicationNodeFactory
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.node.DrawModifierNode
import androidx.compose.ui.node.invalidateDraw
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.vleerapp.vleer.R
import kotlinx.coroutines.launch

object Vleer {
    val background = Color(0xFF121212)
    val element = Color(0xFF1A1A1A)
    val elementHover = Color(0xFF242424)
    val border = Color(0xFF535353)
    val accent = Color(0xFFA058FF)
    val text = Color(0xFFE6E6E6)
    val textSecondary = Color(0xFFABABAB)
    val textMuted = Color(0xFF303030)
    val destructive = Color(0xFFFF5858)
    val warning = Color(0xFFFFAA2A)

    val margin = 20.dp
    val gap = 16.dp
    val rowPadding = 4.dp
    val gapSmall = 8.dp
    val section = 32.dp
    val rowArt = 52.dp
    val panel = RoundedCornerShape(26.dp)
}

private val Mono = FontFamily(
    Font(R.font.feature_mono_regular, FontWeight.Normal),
    Font(R.font.feature_mono_medium, FontWeight.Medium),
    Font(R.font.feature_mono_bold, FontWeight.Bold),
)

private fun mono(size: Int, weight: FontWeight) = TextStyle(
    fontFamily = Mono,
    fontWeight = weight,
    fontSize = size.sp,
    fontFeatureSettings = "\"liga\" 0, \"calt\" 0",
)

object Type {
    val pageTitle = mono(34, FontWeight.Bold)
    val sectionTitle = mono(20, FontWeight.Bold)
    val body = mono(17, FontWeight.Medium)
    val subtext = mono(13, FontWeight.Medium)
    val badge = mono(12, FontWeight.Medium)
    val subtextRegular = mono(13, FontWeight.Normal)
    val subtextStrong = mono(13, FontWeight.Bold)
}

object Dim : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = PressNode(interactionSource, true)
    override fun equals(other: Any?) = other === this
    override fun hashCode() = -2
}

private object Press : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = PressNode(interactionSource, false)
    override fun equals(other: Any?) = other === this
    override fun hashCode() = -1
}

private class PressNode(private val source: InteractionSource, private val dim: Boolean) : Modifier.Node(), DrawModifierNode {
    private var pressed = false

    override fun onAttach() {
        coroutineScope.launch {
            var count = 0
            source.interactions.collect {
                when (it) {
                    is PressInteraction.Press -> count++
                    is PressInteraction.Release, is PressInteraction.Cancel -> count--
                }
                pressed = count > 0
                invalidateDraw()
            }
        }
    }

    override fun ContentDrawScope.draw() {
        if (pressed && dim) {
            drawIntoCanvas {
                it.saveLayer(Rect(Offset.Zero, size).inflate(size.minDimension), Paint().apply { alpha = 0.6f })
                drawContent()
                it.restore()
            }
            return
        }
        drawContent()
        if (pressed) drawRect(Color.White.copy(alpha = 0.06f))
    }
}

@Composable
fun VleerTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Vleer.accent,
            onPrimary = Vleer.text,
            secondary = Vleer.accent,
            secondaryContainer = Vleer.elementHover,
            onSecondaryContainer = Vleer.accent,
            background = Vleer.background,
            onBackground = Vleer.text,
            surface = Vleer.background,
            onSurface = Vleer.text,
            onSurfaceVariant = Vleer.textSecondary,
            surfaceContainer = Vleer.element,
            surfaceContainerHigh = Vleer.element,
            surfaceContainerHighest = Vleer.elementHover,
            outline = Vleer.border,
            outlineVariant = Vleer.elementHover,
            error = Vleer.destructive,
        ),
        typography = Typography(
            headlineLarge = Type.pageTitle,
            titleLarge = Type.sectionTitle,
            titleMedium = Type.body,
            bodyLarge = Type.body,
            bodyMedium = Type.subtext,
            bodySmall = Type.subtext,
            labelLarge = Type.body,
            labelMedium = Type.subtext,
            labelSmall = Type.subtext,
        ),
        shapes = Shapes(
            extraSmall = Vleer.panel,
            small = RoundedCornerShape(12.dp),
            medium = RoundedCornerShape(16.dp),
            large = Vleer.panel,
            extraLarge = RoundedCornerShape(34.dp),
        ),
    ) {
        CompositionLocalProvider(LocalIndication provides Press, content = content)
    }
}
