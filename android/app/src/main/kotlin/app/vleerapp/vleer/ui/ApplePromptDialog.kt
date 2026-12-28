package app.vleerapp.vleer.ui

import androidx.compose.ui.draw.clip
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.KeyboardType
import app.vleerapp.vleer.core.ApplePrompts

@Composable
fun ApplePromptDialog() {
    val pending by ApplePrompts.pending.collectAsState()
    val prompt = pending ?: return
    val asksCode = prompt.buttons.isEmpty()
    var code by remember(prompt) { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = {},
        containerColor = Vleer.element,
        title = { Text(prompt.title.ifEmpty { "Verification code" }, style = Type.sectionTitle) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
                Note(prompt.message.ifEmpty { "Enter the 6-digit code from your Apple device or text message." })
                if (asksCode) {
                    BasicTextField(
                        code,
                        { code = it.filter(Char::isDigit).take(6) },
                        Modifier.fillMaxWidth().clip(CircleShape).background(Vleer.elementHover).padding(Vleer.gap),
                        textStyle = Type.body.copy(color = Vleer.text),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                        cursorBrush = SolidColor(Vleer.accent),
                        singleLine = true,
                    )
                }
            }
        },
        confirmButton = {
            if (asksCode) {
                TextButton({ ApplePrompts.answer(prompt, code) }, enabled = code.length == 6) {
                    Text("Continue", style = Type.body)
                }
            } else {
                Column {
                    prompt.buttons.forEachIndexed { index, label ->
                        TextButton({ ApplePrompts.answer(prompt, index.toString()) }) { Text(label, style = Type.body) }
                    }
                }
            }
        },
        dismissButton = {
            if (asksCode) {
                TextButton({ ApplePrompts.answer(prompt, null) }) { Text("Cancel", style = Type.body) }
            }
        },
    )
}
