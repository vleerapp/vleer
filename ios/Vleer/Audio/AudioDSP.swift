import Darwin
import Foundation

struct BiquadCoefficients {
    var b0 = 1.0
    var b1 = 0.0
    var b2 = 0.0
    var a1 = 0.0
    var a2 = 0.0

    static let passthrough = BiquadCoefficients()

    static func peaking(frequency: Double, q: Double, gainDb: Double, sampleRate: Double) -> BiquadCoefficients {
        if gainDb == 0 || gainDb.isNaN || sampleRate <= 0 {
            return .passthrough
        }
        guard frequency.isFinite, frequency > 0, frequency < sampleRate * 0.45 else {
            return .passthrough
        }
        let clampedQ = q.isNaN ? 1.461 : min(max(q, 0.2), 12)
        let a = pow(10, gainDb / 40)
        let omega = 2 * Double.pi * frequency / sampleRate
        let alpha = sin(omega) / (2 * clampedQ)
        let cosine = cos(omega)
        let a0 = 1 + alpha / a
        return BiquadCoefficients(
            b0: (1 + alpha * a) / a0,
            b1: (-2 * cosine) / a0,
            b2: (1 - alpha * a) / a0,
            a1: (-2 * cosine) / a0,
            a2: (1 - alpha / a) / a0
        )
    }
}

extension BiquadCoefficients {
    func magnitudeDb(frequency: Double, sampleRate: Double) -> Double {
        let omega = 2 * Double.pi * frequency / sampleRate
        let c1 = cos(omega), s1 = sin(omega)
        let c2 = cos(2 * omega), s2 = sin(2 * omega)
        let numReal = b0 + b1 * c1 + b2 * c2
        let numImag = -(b1 * s1 + b2 * s2)
        let denReal = 1 + a1 * c1 + a2 * c2
        let denImag = -(a1 * s1 + a2 * s2)
        let numerator = numReal * numReal + numImag * numImag
        let denominator = denReal * denReal + denImag * denImag
        guard denominator > 0, numerator > 0 else { return 0 }
        return 10 * log10(numerator / denominator)
    }
}

struct EqualizerSettings {
    var enabled = false
    var frequencies: [Double] = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000]
    var gains: [Double] = Array(repeating: 0, count: 10)
    var qValues: [Double] = Array(repeating: 1.461, count: 10)
}

final class AudioDSP: @unchecked Sendable {
    static let maxBands = 16
    static let maxChannels = 8
    private static let ceiling: Float = 1
    private static let releaseSeconds = 0.2
    private static let normRampSeconds = 0.5
    private static let quiet = 1e-30
    private static let flushInterval = 512

    private var lock = os_unfair_lock()
    private var pendingSettings = EqualizerSettings()
    private var pendingNorm: Float = 1
    private var dirty = true

    private let coefficients = UnsafeMutablePointer<BiquadCoefficients>.allocate(capacity: AudioDSP.maxBands)
    private var bandCount = 0
    private var norm: Float = 1
    private var normTarget: Float = 1
    private var preamp = 1.0
    private var reduction: Float = 1
    private var processLock = os_unfair_lock()
    private(set) var supportsProcessing = true

    private let state = UnsafeMutablePointer<Double>.allocate(capacity: AudioDSP.maxChannels * AudioDSP.maxBands * 2)
    private var sampleRate = 44100.0
    private var sinceFlush = 0

    let spectrum = SpectrumAnalyzer()

    init() {
        coefficients.initialize(repeating: .passthrough, count: AudioDSP.maxBands)
        state.initialize(repeating: 0, count: AudioDSP.maxChannels * AudioDSP.maxBands * 2)
    }

    deinit {
        coefficients.deallocate()
        state.deallocate()
    }

    func configure(settings: EqualizerSettings) {
        os_unfair_lock_lock(&lock)
        pendingSettings = settings
        dirty = true
        os_unfair_lock_unlock(&lock)
    }

    func setNormalization(_ gain: Float, immediately: Bool = false) {
        os_unfair_lock_lock(&lock)
        pendingNorm = gain
        if immediately {
            norm = gain
        }
        dirty = true
        os_unfair_lock_unlock(&lock)
    }

    func prepare(sampleRate: Double, isFloat32: Bool = true) {
        supportsProcessing = isFloat32
        os_unfair_lock_lock(&lock)
        self.sampleRate = sampleRate
        dirty = true
        os_unfair_lock_unlock(&lock)
        spectrum.prepare(sampleRate: sampleRate)
        resetState()
    }

    func resetState() {
        state.update(repeating: 0, count: AudioDSP.maxChannels * AudioDSP.maxBands * 2)
        sinceFlush = 0
        reduction = 1
    }

    private func refreshIfNeeded() {
        guard os_unfair_lock_trylock(&lock) else { return }
        defer { os_unfair_lock_unlock(&lock) }
        guard dirty else { return }
        dirty = false
        let settings = pendingSettings
        let count = min(settings.frequencies.count, settings.gains.count, settings.qValues.count, AudioDSP.maxBands)
        bandCount = count
        for index in 0..<count {
            let gain = settings.enabled ? settings.gains[index] : 0
            coefficients[index] = .peaking(
                frequency: settings.frequencies[index],
                q: settings.qValues[index],
                gainDb: gain,
                sampleRate: sampleRate
            )
        }
        for index in count..<AudioDSP.maxBands {
            coefficients[index] = .passthrough
        }
        var peak = 0.0
        if count > 0 && settings.enabled {
            let limit = min(20000, sampleRate * 0.45)
            let sweep = sequence(first: 20.0) { $0 * 1.02 }.prefix { $0 < limit }
            for frequency in Array(sweep) + settings.frequencies.prefix(count).filter({ $0 < limit }) {
                var total = 0.0
                for index in 0..<count {
                    total += coefficients[index].magnitudeDb(frequency: frequency, sampleRate: sampleRate)
                }
                peak = max(peak, total)
            }
        }
        preamp = pow(10, -peak / 20)
        normTarget = pendingNorm
    }

    func process(channels: UnsafeMutablePointer<UnsafeMutablePointer<Float>>, channelCount requested: Int, frames: Int, time: Double = -1) {
        guard supportsProcessing, os_unfair_lock_trylock(&processLock) else { return }
        defer { os_unfair_lock_unlock(&processLock) }
        refreshIfNeeded()
        let channelCount = min(requested, AudioDSP.maxChannels)
        let preamp = self.preamp
        let bands = bandCount
        let startNorm = norm
        let target = normTarget
        let step = Float(1 / (sampleRate * AudioDSP.normRampSeconds))
        let delta = target - startNorm
        let direction: Float = delta >= 0 ? 1 : -1
        let magnitude = abs(delta)
        let flushNow = sinceFlush + frames >= AudioDSP.flushInterval

        for channel in 0..<channelCount {
            let samples = channels[channel]
            let base = state + channel * AudioDSP.maxBands * 2
            for frame in 0..<frames {
                var value = Double(samples[frame]) * preamp
                for band in 0..<bands {
                    let c = coefficients[band]
                    let z1 = base + band * 2
                    let z2 = z1 + 1
                    let output = c.b0 * value + z1.pointee
                    z1.pointee = c.b1 * value - c.a1 * output + z2.pointee
                    z2.pointee = c.b2 * value - c.a2 * output
                    value = output
                }
                samples[frame] = Float(value)
            }
            if flushNow {
                for band in 0..<bands {
                    let z1 = base + band * 2
                    let z2 = z1 + 1
                    if abs(z1.pointee) < AudioDSP.quiet && abs(z2.pointee) < AudioDSP.quiet {
                        z1.pointee = 0
                        z2.pointee = 0
                    }
                }
            }
        }

        let release = Float(1 / (sampleRate * AudioDSP.releaseSeconds))
        for frame in 0..<frames {
            let gain = startNorm + direction * min(magnitude, step * Float(frame + 1))
            var peak: Float = 0
            for channel in 0..<channelCount {
                peak = max(peak, abs(channels[channel][frame] * gain))
            }
            reduction = min(reduction + (1 - reduction) * release, 1)
            if peak * reduction > AudioDSP.ceiling {
                reduction = AudioDSP.ceiling / peak
            }
            for channel in 0..<channelCount {
                channels[channel][frame] *= gain * reduction
            }
        }

        if channelCount > 0 {
            spectrum.feed(channels: channels, channelCount: channelCount, frames: frames, time: time)
        }

        let travelled = min(magnitude, step * Float(frames))
        norm = startNorm + direction * travelled
        sinceFlush = flushNow ? 0 : sinceFlush + frames
    }
}
