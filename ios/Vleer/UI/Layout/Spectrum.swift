import Accelerate
import SwiftUI

private final class SpectrumBars {
    private static let barWidth = 4.0
    private static let barGap = 2.0
    private static let lowFrequency = 30.0
    private static let highFrequency = 16000.0
    private static let floorDb: Float = -70
    private static let maxDb: Float = -6
    private static let attack: Float = 40
    private static let release: Float = 10
    private static let holdGravity: Float = 0.05
    private static let epsilon: Float = 0.002
    private static let silentAfter = 0.15
    private static let windowGain: Float = 4
    private static let capHeight = 2.0
    private static let ceiling = 0.94
    private static let beatAverageTau: Float = 0.4
    private static let beatAverageWeight: Float = 0.9
    private static let beatGate: Float = 0.08
    private static let beatGain: Float = 2.5

    private var lastTick: Date?
    private var samples: [Float] = []
    private var targets: [Float] = []
    private var averages: [Float] = []
    private var seeded = false
    private var levels: [Float] = []
    private var holds: [Float] = []
    private var holdVelocity: [Float] = []
    private var setup: FFTSetup?
    private var setupSize = 0
    private var window: [Float] = []

    deinit {
        if let setup {
            vDSP_destroy_fftsetup(setup)
        }
    }

    private func prepare(size: Int) {
        guard setupSize != size else { return }
        if let setup {
            vDSP_destroy_fftsetup(setup)
        }
        setupSize = size
        setup = vDSP_create_fftsetup(vDSP_Length(size.trailingZeroBitCount), FFTRadix(kFFTRadix2))
        window = [Float](repeating: 0, count: size)
        vDSP_hann_window(&window, vDSP_Length(size), Int32(vDSP_HANN_DENORM))
    }

    private func magnitudes(size: Int) -> [Float] {
        guard let setup else { return [] }
        let half = size / 2
        var windowed = [Float](repeating: 0, count: size)
        samples.withUnsafeBufferPointer { input in
            vDSP_vmul(input.baseAddress! + (input.count - size), 1, window, 1, &windowed, 1, vDSP_Length(size))
        }
        var real = [Float](repeating: 0, count: half)
        var imaginary = [Float](repeating: 0, count: half)
        var result = [Float](repeating: 0, count: half)
        real.withUnsafeMutableBufferPointer { realPointer in
            imaginary.withUnsafeMutableBufferPointer { imaginaryPointer in
                var split = DSPSplitComplex(realp: realPointer.baseAddress!, imagp: imaginaryPointer.baseAddress!)
                windowed.withUnsafeBufferPointer { input in
                    input.baseAddress!.withMemoryRebound(to: DSPComplex.self, capacity: half) { complex in
                        vDSP_ctoz(complex, 2, &split, 1, vDSP_Length(half))
                    }
                }
                vDSP_fft_zrip(setup, &split, 1, vDSP_Length(size.trailingZeroBitCount), FFTDirection(FFT_FORWARD))
                vDSP_zvabs(&split, 1, &result, 1, vDSP_Length(half))
            }
        }
        var scale = 1 / Float(2 * size)
        vDSP_vsmul(result, 1, &scale, &result, 1, vDSP_Length(half))
        return result
    }

    private func analyze(count: Int, size: Int, rate: Double, emphasize: Bool, elapsed: Float) {
        guard samples.count >= size, rate > 0 else { return }
        prepare(size: size)
        let data = magnitudes(size: size)
        guard !data.isEmpty else { return }
        let binWidth = rate / Double(size)
        let ratio = Self.highFrequency / Self.lowFrequency
        let averageAlpha = 1 - exp(-elapsed / Self.beatAverageTau)
        for index in 0..<count {
            let low = Self.lowFrequency * pow(ratio, Double(index) / Double(count))
            let high = Self.lowFrequency * pow(ratio, Double(index + 1) / Double(count))
            let lowBin = min(Int(low / binWidth), data.count - 1)
            let highBin = min(max(Int((high / binWidth).rounded(.up)), lowBin + 1), data.count)
            let peak = data[lowBin..<max(highBin, lowBin + 1)].max() ?? 0
            let decibels = 20 * log10(peak * Self.windowGain + 1e-9)
            let level = max((decibels - Self.floorDb) / (Self.maxDb - Self.floorDb), 0)
            if emphasize {
                if !seeded {
                    averages[index] = level
                }
                let average = averages[index]
                averages[index] += (level - average) * averageAlpha
                let beat = max((level - average * Self.beatAverageWeight - Self.beatGate) * Self.beatGain, 0)
                targets[index] = max(beat, pow(level, 4))
            } else {
                averages[index] = level
                targets[index] = level
            }
        }
    }

    private func step(analyzer: SpectrumAnalyzer, time: Double?, width: Double, size: Int, emphasize: Bool, now: Date) {
        let delta = Float(min(lastTick.map { now.timeIntervalSince($0) } ?? 1.0 / 60.0, 0.1))
        lastTick = now
        let count = min(max(Int(width / (Self.barWidth + Self.barGap)), 16), 512)
        if levels.count != count {
            targets = [Float](repeating: 0, count: count)
            averages = targets
            levels = targets
            holds = targets
            holdVelocity = targets
            seeded = false
        }
        if let time, analyzer.window(at: time, count: size, into: &samples) {
            analyze(count: count, size: size, rate: analyzer.sampleRate, emphasize: emphasize, elapsed: delta)
            seeded = true
        } else {
            targets = [Float](repeating: 0, count: count)
        }
        for index in 0..<count {
            let target = targets[index]
            let rate = target > levels[index] ? Self.attack : Self.release
            levels[index] += (target - levels[index]) * min(rate * delta, 1)
            if levels[index] >= holds[index] {
                holds[index] = levels[index]
                holdVelocity[index] = 0
            } else {
                holdVelocity[index] += Self.holdGravity * delta
                holds[index] = max(holds[index] - holdVelocity[index] * delta, levels[index])
            }
        }
    }

    private static func soft(_ level: Float) -> Double {
        let knee: Float = 0.6
        guard level > knee else { return Double(level) }
        return Double(knee + (1 - knee) * (1 - exp(-(level - knee) / (1 - knee))))
    }

    func draw(
        _ context: GraphicsContext,
        size canvas: CGSize,
        analyzer: SpectrumAnalyzer,
        time: Double?,
        fft: Int,
        emphasize: Bool,
        caps: Bool,
        now: Date
    ) {
        step(analyzer: analyzer, time: time, width: canvas.width, size: fft, emphasize: emphasize, now: now)
        guard !levels.isEmpty else { return }
        let stride = canvas.width / Double(levels.count)
        let width = max(stride - Self.barGap, 1)
        var bars = Path()
        var markers = Path()
        for index in levels.indices {
            let x = Double(index) * stride
            if levels[index] > Self.epsilon {
                let height = Self.soft(levels[index]) * Self.ceiling * canvas.height
                bars.addRect(CGRect(x: x, y: canvas.height - height, width: width, height: height))
            }
            if caps && holds[index] > Self.epsilon {
                let bottom = min(Self.soft(holds[index]) * Self.ceiling * canvas.height, canvas.height - Self.capHeight)
                markers.addRect(CGRect(x: x, y: canvas.height - bottom - Self.capHeight, width: width, height: Self.capHeight))
            }
        }
        context.fill(bars, with: .color(Theme.textMuted))
        context.fill(markers, with: .color(Theme.textMuted.opacity(0.6)))
    }
}

struct SpectrumView: View {
    @Environment(Engine.self) private var engine
    @State private var bars = SpectrumBars()
    @State private var idle = false

    var body: some View {
        let appearance = engine.appearance
        TimelineView(.animation(minimumInterval: 1.0 / 60.0, paused: idle)) { timeline in
            Canvas { context, size in
                bars.draw(
                    context,
                    size: size,
                    analyzer: engine.player.dsp.spectrum,
                    time: engine.player.isPlaying ? engine.player.audioTime : nil,
                    fft: Int(appearance.fftSize),
                    emphasize: appearance.emphasizeBeats,
                    caps: appearance.peakCaps,
                    now: timeline.date
                )
            }
        }
        .allowsHitTesting(false)
        .task(id: engine.player.isPlaying) {
            if engine.player.isPlaying {
                idle = false
            } else {
                try? await Task.sleep(for: .seconds(2))
                if !Task.isCancelled {
                    idle = true
                }
            }
        }
    }
}
