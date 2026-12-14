package app.vleerapp.vleer.playback

import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.log10
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin

class Bands(
    val enabled: Boolean,
    val frequencies: List<Int>,
    val gains: List<Float>,
    val qValues: List<Float>,
)

object Equalizer {
    @Volatile var bands = Bands(false, emptyList(), emptyList(), emptyList())
}

private class Biquad(val b0: Double, val b1: Double, val b2: Double, val a1: Double, val a2: Double) {
    fun magnitude(frequency: Double, rate: Double): Double {
        val omega = 2 * PI * frequency / rate
        val c1 = cos(omega)
        val s1 = sin(omega)
        val c2 = cos(2 * omega)
        val s2 = sin(2 * omega)
        val numerator = (b0 + b1 * c1 + b2 * c2).pow(2) + (b1 * s1 + b2 * s2).pow(2)
        val denominator = (1 + a1 * c1 + a2 * c2).pow(2) + (a1 * s1 + a2 * s2).pow(2)
        return if (numerator > 0 && denominator > 0) 10 * log10(numerator / denominator) else 0.0
    }

    companion object {
        fun peaking(frequency: Double, q: Double, gain: Double, rate: Double): Biquad? {
            if (gain == 0.0 || gain.isNaN() || frequency <= 0 || frequency >= rate * 0.45) return null
            val a = 10.0.pow(gain / 40)
            val omega = 2 * PI * frequency / rate
            val alpha = sin(omega) / (2 * if (q.isNaN()) 1.461 else q.coerceIn(0.2, 12.0))
            val cosine = cos(omega)
            val a0 = 1 + alpha / a
            return Biquad(
                (1 + alpha * a) / a0,
                -2 * cosine / a0,
                (1 - alpha * a) / a0,
                -2 * cosine / a0,
                (1 - alpha / a) / a0,
            )
        }
    }
}

class Chain(private val channels: Int, private val rate: Int, private var norm: Float) {
    private var applied: Bands? = null
    private var filters = emptyList<Biquad>()
    private var state = DoubleArray(0)
    private var preamp = 1.0
    private var reduction = 1f

    fun reset() {
        state.fill(0.0)
        reduction = 1f
    }

    private fun refresh() {
        val bands = Equalizer.bands
        if (bands === applied) return
        applied = bands
        val count = minOf(bands.frequencies.size, bands.gains.size, bands.qValues.size)
        filters = if (!bands.enabled) {
            emptyList()
        } else {
            (0 until count).mapNotNull {
                Biquad.peaking(
                    bands.frequencies[it].toDouble(),
                    bands.qValues[it].toDouble(),
                    bands.gains[it].toDouble(),
                    rate.toDouble(),
                )
            }
        }
        if (state.size != filters.size * channels * 2) state = DoubleArray(filters.size * channels * 2)
        var peak = 0.0
        if (filters.isNotEmpty()) {
            val limit = min(20000.0, rate * 0.45)
            val sweep = generateSequence(20.0) { it * 1.02 }.takeWhile { it < limit }
            for (frequency in sweep + bands.frequencies.map { it.toDouble() }.filter { it < limit }) {
                peak = max(peak, filters.sumOf { it.magnitude(frequency, rate.toDouble()) })
            }
        }
        preamp = 10.0.pow(-peak / 20)
    }

    fun process(samples: FloatArray, target: Float) {
        refresh()
        val frames = samples.size / channels
        for (channel in 0 until channels) {
            val base = channel * filters.size * 2
            for (frame in 0 until frames) {
                val index = frame * channels + channel
                var value = samples[index] * preamp
                for (band in filters.indices) {
                    val filter = filters[band]
                    val z = base + band * 2
                    val output = filter.b0 * value + state[z]
                    state[z] = filter.b1 * value - filter.a1 * output + state[z + 1]
                    state[z + 1] = filter.b2 * value - filter.a2 * output
                    value = output
                }
                samples[index] = value.toFloat()
            }
        }
        val step = 1f / (rate * 0.5f)
        val release = 1f / (rate * 0.2f)
        for (frame in 0 until frames) {
            norm = if (norm < target) min(norm + step, target) else max(norm - step, target)
            var peak = 0f
            for (channel in 0 until channels) peak = max(peak, abs(samples[frame * channels + channel] * norm))
            reduction = min(reduction + (1 - reduction) * release, 1f)
            if (peak * reduction > 1f) reduction = 1f / peak
            for (channel in 0 until channels) samples[frame * channels + channel] *= norm * reduction
        }
    }
}

object Tap {
    private const val SIZE = 1 shl 17
    private val ring = FloatArray(SIZE)
    @Volatile private var written = 0L
    @Volatile var latency = 0L
    @Volatile var rate = 44100
        private set
    private var factor = 1

    fun prepare(sampleRate: Int) {
        factor = max(ceil(sampleRate / 48000.0).toInt(), 1)
        rate = sampleRate / factor
        latency = 0
    }

    fun delay(frames: Long) {
        latency = frames / factor
    }

    fun feed(samples: FloatArray, channels: Int) {
        val kept = samples.size / channels / factor
        val scale = 1f / (channels * factor)
        var position = written
        for (index in 0 until kept) {
            var sum = 0f
            val start = index * factor * channels
            for (offset in 0 until factor * channels) sum += samples[start + offset]
            ring[(position++ and (SIZE - 1L)).toInt()] = sum * scale
        }
        written = position
    }

    fun end() = written - latency

    fun window(end: Long, into: FloatArray): Boolean {
        val start = end - into.size
        if (start < 0 || end > written || written - start > SIZE) return false
        for (index in into.indices) into[index] = ring[((start + index) and (SIZE - 1L)).toInt()]
        return true
    }
}

private class Fft(val size: Int) {
    private val window = FloatArray(size) { (0.5 - 0.5 * cos(2 * PI * it / size)).toFloat() }
    private val cosines = FloatArray(size / 2) { cos(-2 * PI * it / size).toFloat() }
    private val sines = FloatArray(size / 2) { sin(-2 * PI * it / size).toFloat() }
    private val real = FloatArray(size)
    private val imaginary = FloatArray(size)
    val samples = FloatArray(size)
    val magnitudes = FloatArray(size / 2)

    fun run() {
        val bits = size.countTrailingZeroBits()
        for (index in 0 until size) {
            val target = Integer.reverse(index) ushr (32 - bits)
            real[target] = samples[index] * window[index]
            imaginary[index] = 0f
        }
        var length = 2
        while (length <= size) {
            val half = length / 2
            val stride = size / length
            for (start in 0 until size step length) {
                for (offset in 0 until half) {
                    val low = start + offset
                    val high = low + half
                    val cosine = cosines[offset * stride]
                    val sine = sines[offset * stride]
                    val re = real[high] * cosine - imaginary[high] * sine
                    val im = real[high] * sine + imaginary[high] * cosine
                    real[high] = real[low] - re
                    imaginary[high] = imaginary[low] - im
                    real[low] += re
                    imaginary[low] += im
                }
            }
            length *= 2
        }
        for (index in magnitudes.indices) magnitudes[index] = hypot(real[index], imaginary[index]) / size
    }
}

object Meter {
    private val ranges = arrayOf(20f to 150f, 150f to 2000f, 2000f to 8000f, 8000f to 20000f)
    private val attack = floatArrayOf(0.45f, 0.35f, 0.25f, 0.40f)
    private val release = floatArrayOf(0.12f, 0.10f, 0.08f, 0.11f)
    private val reference = floatArrayOf(0.02f, 0.02f, 0.02f, 0.02f)
    private val smoothed = FloatArray(4)
    private val fft = Fft(1024)
    private var analyzed = -1L

    fun bands(): FloatArray {
        val end = Tap.end()
        if (end == analyzed) return smoothed
        analyzed = end
        val energies = FloatArray(4)
        if (Tap.window(end, fft.samples)) {
            fft.run()
            val width = Tap.rate.toFloat() / fft.size
            for (band in 0 until 4) {
                val low = max(1, ceil(ranges[band].first / width).toInt())
                val high = min(fft.size / 2 - 1, (ranges[band].second / width).toInt())
                var peak = 0f
                for (bin in low..high) peak = max(peak, fft.magnitudes[bin] * 2)
                reference[band] = if (peak > reference[band]) peak else max(reference[band] * 0.9985f, 0.0005f)
                energies[band] = (peak / reference[band]).coerceIn(0f, 1f)
            }
        }
        for (band in 0 until 4) {
            val alpha = if (energies[band] > smoothed[band]) attack[band] else release[band]
            smoothed[band] = (smoothed[band] * (1 - alpha) + energies[band] * alpha).coerceIn(0f, 1f)
        }
        return smoothed
    }
}

class Spectrum {
    private var fft = Fft(1024)
    private var targets = FloatArray(0)
    private var averages = FloatArray(0)
    private var seeded = false
    private var last = 0L
    var levels = FloatArray(0)
        private set
    var holds = FloatArray(0)
        private set
    private var velocity = FloatArray(0)

    fun step(count: Int, size: Int, emphasize: Boolean, playing: Boolean, now: Long) {
        val elapsed = if (last == 0L) 1f / 60 else min((now - last) / 1_000_000_000f, 0.1f)
        last = now
        if (levels.size != count) {
            targets = FloatArray(count)
            averages = FloatArray(count)
            levels = FloatArray(count)
            holds = FloatArray(count)
            velocity = FloatArray(count)
            seeded = false
        }
        if (fft.size != size && size > 0 && size and (size - 1) == 0) fft = Fft(size)
        if (playing && Tap.window(Tap.end(), fft.samples)) {
            analyze(emphasize, elapsed)
            seeded = true
        } else {
            targets.fill(0f)
        }
        for (index in 0 until count) {
            val target = targets[index]
            val rate = if (target > levels[index]) 40f else 10f
            levels[index] += (target - levels[index]) * min(rate * elapsed, 1f)
            if (levels[index] >= holds[index]) {
                holds[index] = levels[index]
                velocity[index] = 0f
            } else {
                velocity[index] += 0.05f * elapsed
                holds[index] = max(holds[index] - velocity[index] * elapsed, levels[index])
            }
        }
    }

    private fun analyze(emphasize: Boolean, elapsed: Float) {
        fft.run()
        val data = fft.magnitudes
        val width = Tap.rate.toFloat() / fft.size
        val alpha = 1 - exp(-elapsed / 0.4f)
        val count = levels.size
        for (index in 0 until count) {
            val low = 30f * (16000f / 30f).pow(index.toFloat() / count)
            val high = 30f * (16000f / 30f).pow((index + 1f) / count)
            val first = min((low / width).toInt(), data.size - 1)
            val last = min(max(ceil(high / width).toInt(), first + 1), data.size)
            var peak = 0f
            for (bin in first until last) peak = max(peak, data[bin])
            val level = max((20 * log10(peak * 4 + 1e-9f) + 70) / 64, 0f)
            if (emphasize) {
                if (!seeded) averages[index] = level
                val average = averages[index]
                averages[index] += (level - average) * alpha
                targets[index] = max(max((level - average * 0.9f - 0.08f) * 2.5f, 0f), level.pow(4))
            } else {
                averages[index] = level
                targets[index] = level
            }
        }
    }
}
