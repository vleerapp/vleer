import Accelerate
import Darwin
import Foundation

final class SpectrumAnalyzer: @unchecked Sendable {
    private static let size = 1024
    private static let log2Size = vDSP_Length(10)

    private var lock = os_unfair_lock()
    private var published: [Float] = [0, 0, 0, 0]

    private var sampleRate = 44100.0
    private var window = [Float](repeating: 0, count: SpectrumAnalyzer.size)
    private var buffer = [Float](repeating: 0, count: SpectrumAnalyzer.size)
    private var windowed = [Float](repeating: 0, count: SpectrumAnalyzer.size)
    private var filled = 0
    private let setup: FFTSetup
    private var real = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var imaginary = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var magnitudes = [Float](repeating: 0, count: SpectrumAnalyzer.size / 2)
    private var peakReference: [Float] = [0.02, 0.02, 0.02, 0.02]
    private var smoothed: [Float] = [0, 0, 0, 0]

    private let attack: [Float] = [0.45, 0.35, 0.25, 0.40]
    private let release: [Float] = [0.12, 0.10, 0.08, 0.11]
    private let ranges: [(Float, Float)] = [(20, 150), (150, 2000), (2000, 8000), (8000, 20000)]

    init() {
        setup = vDSP_create_fftsetup(SpectrumAnalyzer.log2Size, FFTRadix(kFFTRadix2))!
        vDSP_hann_window(&window, vDSP_Length(SpectrumAnalyzer.size), Int32(vDSP_HANN_NORM))
    }

    deinit {
        vDSP_destroy_fftsetup(setup)
    }

    func prepare(sampleRate: Double) {
        self.sampleRate = sampleRate
    }

    func reset() {
        filled = 0
        smoothed = [0, 0, 0, 0]
        peakReference = [0.02, 0.02, 0.02, 0.02]
        os_unfair_lock_lock(&lock)
        published = [0, 0, 0, 0]
        os_unfair_lock_unlock(&lock)
    }

    func bands() -> [Float] {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        return published
    }

    func feed(channels: UnsafeMutablePointer<UnsafeMutablePointer<Float>>, channelCount: Int, frames: Int) {
        var frame = 0
        while frame < frames {
            let take = min(frames - frame, SpectrumAnalyzer.size - filled)
            for offset in 0..<take {
                var sum: Float = 0
                for channel in 0..<channelCount {
                    sum += channels[channel][frame + offset]
                }
                buffer[filled + offset] = sum / Float(channelCount)
            }
            filled += take
            frame += take
            if filled == SpectrumAnalyzer.size {
                analyze()
                filled = 0
            }
        }
    }

    private func analyze() {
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

        for band in 0..<4 {
            let alpha = energies[band] > smoothed[band] ? attack[band] : release[band]
            smoothed[band] = min(max(smoothed[band] * (1 - alpha) + energies[band] * alpha, 0), 1)
        }

        os_unfair_lock_lock(&lock)
        published = smoothed
        os_unfair_lock_unlock(&lock)
    }
}
