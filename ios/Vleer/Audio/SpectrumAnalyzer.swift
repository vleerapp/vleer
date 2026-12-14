import Accelerate
import Darwin
import Foundation

final class SpectrumAnalyzer: @unchecked Sendable {
    private static let size = 1024
    private static let log2Size = vDSP_Length(10)
    private static let capacity = 1 << 20

    private var lock = os_unfair_lock()
    private let tap = UnsafeMutablePointer<Float>.allocate(capacity: SpectrumAnalyzer.capacity)
    private var validFrom = 0
    private var written = 0
    private var anchor = 0.0
    private var anchored = false
    private var lastTime = -1.0
    private var rate = 44100.0
    private var factor = 1

    private var window = [Float](repeating: 0, count: SpectrumAnalyzer.size)
    private var buffer: [Float] = []
    private var windowed = [Float](repeating: 0, count: SpectrumAnalyzer.size)
    private let setup: FFTSetup
    private var real = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var imaginary = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var magnitudes = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var peakReference: [Float] = [0.02, 0.02, 0.02, 0.02]
    private var smoothed: [Float] = [0, 0, 0, 0]
    private var analyzedTime = -1.0

    private let attack: [Float] = [0.45, 0.35, 0.25, 0.40]
    private let release: [Float] = [0.12, 0.10, 0.08, 0.11]
    private let ranges: [(Float, Float)] = [(20, 150), (150, 2000), (2000, 8000), (8000, 20000)]

    init() {
        tap.initialize(repeating: 0, count: SpectrumAnalyzer.capacity)
        setup = vDSP_create_fftsetup(SpectrumAnalyzer.log2Size, FFTRadix(kFFTRadix2))!
        vDSP_hann_window(&window, vDSP_Length(SpectrumAnalyzer.size), Int32(vDSP_HANN_NORM))
    }

    deinit {
        tap.deallocate()
        vDSP_destroy_fftsetup(setup)
    }

    func prepare(sampleRate: Double) {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        factor = max(Int((sampleRate / 48000).rounded(.up)), 1)
        rate = sampleRate / Double(factor)
        validFrom = 0
        written = 0
        anchored = false
        lastTime = -1
    }

    var sampleRate: Double {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        return rate
    }

    func feed(channels: UnsafeMutablePointer<UnsafeMutablePointer<Float>>, channelCount: Int, frames: Int, time: Double) {
        guard channelCount > 0, frames > 0, frames <= SpectrumAnalyzer.capacity, time >= 0, time.isFinite else { return }
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        guard time != lastTime else { return }
        lastTime = time
        let kept = frames / factor
        let observed = time * rate - Double(written)
        if !anchored || abs(observed - anchor) > rate * 0.3 {
            anchor = observed
            anchored = true
            validFrom = written
        } else {
            anchor += (observed - anchor) * 0.05
        }
        let scale = 1 / Float(channelCount * factor)
        for index in 0..<kept {
            var sum: Float = 0
            for channel in 0..<channelCount {
                for offset in 0..<factor {
                    sum += channels[channel][index * factor + offset]
                }
            }
            tap[(written + index) & (SpectrumAnalyzer.capacity - 1)] = sum * scale
        }
        written += kept
        validFrom = max(validFrom, written - SpectrumAnalyzer.capacity)
    }

    @discardableResult
    func window(at time: Double, count: Int, into samples: inout [Float]) -> Bool {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        guard anchored, time >= 0, time.isFinite else { return false }
        var end = Int((time * rate - anchor).rounded())
        if end > written {
            guard Double(end - written) < rate / 10 else { return false }
            end = written
        }
        guard end - count >= validFrom else { return false }
        samples.removeAll(keepingCapacity: true)
        let start = (end - count) & (SpectrumAnalyzer.capacity - 1)
        let first = min(count, SpectrumAnalyzer.capacity - start)
        samples.append(contentsOf: UnsafeBufferPointer(start: tap + start, count: first))
        samples.append(contentsOf: UnsafeBufferPointer(start: tap, count: count - first))
        return true
    }

    func bands(at time: Double) -> [Float] {
        guard time != analyzedTime else { return smoothed }
        analyzedTime = time
        var energies: [Float] = [0, 0, 0, 0]
        if window(at: time, count: SpectrumAnalyzer.size, into: &buffer) {
            energies = analyze()
        }
        for band in 0..<4 {
            let alpha = energies[band] > smoothed[band] ? attack[band] : release[band]
            smoothed[band] = min(max(smoothed[band] * (1 - alpha) + energies[band] * alpha, 0), 1)
        }
        return smoothed
    }

    private func analyze() -> [Float] {
        let size = SpectrumAnalyzer.size
        let half = size / 2
        vDSP_vmul(buffer, 1, window, 1, &windowed, 1, vDSP_Length(size))

        real.withUnsafeMutableBufferPointer { realPointer in
            imaginary.withUnsafeMutableBufferPointer { imaginaryPointer in
                var split = DSPSplitComplex(realp: realPointer.baseAddress!, imagp: imaginaryPointer.baseAddress!)
                windowed.withUnsafeBufferPointer { input in
                    input.baseAddress!.withMemoryRebound(to: DSPComplex.self, capacity: half) { complex in
                        vDSP_ctoz(complex, 2, &split, 1, vDSP_Length(half))
                    }
                }
                vDSP_fft_zrip(setup, &split, 1, SpectrumAnalyzer.log2Size, FFTDirection(FFT_FORWARD))
                vDSP_zvabs(&split, 1, &magnitudes, 1, vDSP_Length(half))
            }
        }

        var scale = 1 / Float(size)
        vDSP_vsmul(magnitudes, 1, &scale, &magnitudes, 1, vDSP_Length(half))

        let binWidth = Float(sampleRate) / Float(size)
        var energies: [Float] = [0, 0, 0, 0]
        for band in 0..<4 {
            let (low, high) = ranges[band]
            var peak: Float = 0
            let lowBin = max(1, Int((low / binWidth).rounded(.up)))
            let highBin = min(half - 1, Int((high / binWidth).rounded(.down)))
            if lowBin <= highBin {
                for bin in lowBin...highBin {
                    peak = max(peak, magnitudes[bin])
                }
            }
            if peak > peakReference[band] {
                peakReference[band] = peak
            } else {
                peakReference[band] = max(peakReference[band] * 0.9985, 0.0005)
            }
            energies[band] = min(max(peak / peakReference[band], 0), 1)
        }
        return energies
    }
}
