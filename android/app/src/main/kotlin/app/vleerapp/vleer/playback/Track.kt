package app.vleerapp.vleer.playback

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Build
import android.os.Process
import uniffi.vleer_ffi.AudioStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.concurrent.thread
import kotlin.math.pow

val Attributes: AudioAttributes = AudioAttributes.Builder()
    .setUsage(AudioAttributes.USAGE_MEDIA)
    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
    .build()

private const val CHUNK_FRAMES = 2048

fun gain(lufs: Float?): Float =
    if (lufs == null) 1f else 10f.pow((-14f - lufs).coerceIn(-12f, 0f) / 20f)

class Track(
    private val stream: AudioStream,
    @Volatile var gain: Float,
    @Volatile private var playing: Boolean,
    private val onFinish: (Track, String?) -> Unit,
) {
    @Volatile var position = 0.0
        private set
    @Volatile private var cancelled = false
    @Volatile private var seekTarget: Double? = null
    private val lock = Object()
    private val worker = thread(name = "vleer-decode") { run() }

    fun play() = signal { playing = true }

    fun pause() = signal { playing = false }

    fun seek(seconds: Double) = signal {
        seekTarget = seconds
        position = seconds
    }

    fun cancel() = signal { cancelled = true }

    private fun signal(change: () -> Unit) = synchronized(lock) {
        change()
        lock.notifyAll()
    }

    private fun run() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
        try {
            val channels = stream.channels().toInt().coerceAtLeast(1)
            val rate = stream.sampleRate().toInt()
            val output = build(channels, rate)
            Tap.prepare(rate)
            try {
                pump(output, channels, rate)
            } finally {
                output.release()
            }
        } catch (error: Exception) {
            if (!cancelled) onFinish(this, error.message ?: "This song could not be played")
        } finally {
            stream.close()
        }
    }

    private fun pump(output: AudioTrack, channels: Int, rate: Int) {
        var base = 0.0
        var written = 0L
        var pending = FloatArray(0)
        var offset = 0
        var end: Long? = null
        var stalled = 0
        var lastHead = -1L
        val chain = Chain(channels, rate, gain)
        while (!cancelled) {
            val target = seekTarget
            if (target != null) {
                seekTarget = null
                val before = base + frames(output).toDouble() / rate
                output.pause()
                output.flush()
                base = if (stream.seek(target)) target else before
                position = base
                chain.reset()
                written = 0
                pending = FloatArray(0)
                offset = 0
                end = null
            }
            if (!playing) {
                output.pause()
                synchronized(lock) {
                    if (!playing && !cancelled && seekTarget == null) lock.wait()
                }
                continue
            }
            if (output.playState != AudioTrack.PLAYSTATE_PLAYING) output.play()
            val head = frames(output)
            if (seekTarget == null) position = base + head.toDouble() / rate
            Tap.delay((written + pending.size - offset) / channels - head)
            if (offset >= pending.size && end == null) {
                pending = decode(channels)
                chain.process(pending, gain)
                Tap.feed(pending, channels)
                offset = 0
                if (pending.isEmpty()) {
                    end = written / channels
                    if (Build.VERSION.SDK_INT < 31) pending = FloatArray(output.bufferSizeInFrames * channels)
                }
            }
            if (offset < pending.size) {
                val count = output.write(pending, offset, pending.size - offset, AudioTrack.WRITE_NON_BLOCKING)
                if (count < 0) {
                    onFinish(this, "Audio output stopped ($count)")
                    return
                }
                offset += count
                written += count
                if (count == 0) Thread.sleep(10)
            }
            val last = end ?: continue
            stalled = if (head == lastHead) stalled + 1 else 0
            lastHead = head
            if (head >= last || stalled > 50) {
                onFinish(this, null)
                return
            }
            Thread.sleep(10)
        }
    }

    private fun frames(output: AudioTrack) = output.playbackHeadPosition.toLong() and 0xFFFFFFFFL

    private fun decode(channels: Int): FloatArray {
        val bytes = stream.readBytes((CHUNK_FRAMES * channels).toUInt())
        val floats = FloatArray(bytes.size / 4)
        ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asFloatBuffer().get(floats)
        return floats
    }

    private fun build(channels: Int, rate: Int): AudioTrack {
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
            .setSampleRate(rate)
        when (channels) {
            1 -> format.setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
            2 -> format.setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
            else -> format.setChannelIndexMask((1 shl channels) - 1)
        }
        val track = AudioTrack.Builder()
            .setAudioAttributes(Attributes)
            .setAudioFormat(format.build())
            .setBufferSizeInBytes(
                maxOf(
                    rate / 4 * channels * 4,
                    AudioTrack.getMinBufferSize(
                        rate,
                        if (channels == 1) AudioFormat.CHANNEL_OUT_MONO else AudioFormat.CHANNEL_OUT_STEREO,
                        AudioFormat.ENCODING_PCM_FLOAT,
                    ),
                ),
            )
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        if (Build.VERSION.SDK_INT >= 31) track.setStartThresholdInFrames(1)
        return track
    }
}
