package app.vleerapp.vleer.core

import kotlinx.coroutines.flow.MutableStateFlow
import uniffi.vleer_ffi.ApplePrompter
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

class ApplePrompt(val title: String, val message: String, val buttons: List<String>) {
    val reply = CompletableFuture<String>()
}


object ApplePrompts : ApplePrompter {
    val pending = MutableStateFlow<ApplePrompt?>(null)

    override fun verificationCode(title: String, message: String): String? =
        ask(ApplePrompt(title, message, emptyList()))

    override fun choose(title: String, message: String, buttons: List<String>): UInt? =
        ask(ApplePrompt(title, message, buttons.ifEmpty { listOf("OK") }))?.toUIntOrNull()

    fun answer(prompt: ApplePrompt, value: String?) {
        pending.compareAndSet(prompt, null)
        if (value == null) prompt.reply.cancel(false) else prompt.reply.complete(value)
    }

    private fun ask(prompt: ApplePrompt): String? {
        pending.value = prompt
        return runCatching { prompt.reply.get(5, TimeUnit.MINUTES) }
            .also { pending.compareAndSet(prompt, null) }
            .getOrNull()
    }
}
