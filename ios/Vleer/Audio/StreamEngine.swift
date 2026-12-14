import AVFoundation
import Foundation
import VleerKit

final class SampleRing: @unchecked Sendable {
    private var lock = os_unfair_lock()
    private let storage: UnsafeMutablePointer<Float>
    let capacity: Int
    private var head = 0
    private var count = 0

    init(capacity: Int) {
        self.capacity = capacity
        storage = UnsafeMutablePointer<Float>.allocate(capacity: capacity)
        storage.initialize(repeating: 0, count: capacity)
    }

    deinit {
        storage.deallocate()
    }

    var available: Int {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        return count
    }

    var space: Int {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        return capacity - count
    }

    func clear() {
        os_unfair_lock_lock(&lock)
        head = 0
        count = 0
        os_unfair_lock_unlock(&lock)
    }

    func write(_ samples: UnsafeBufferPointer<Float>) -> Int {
        guard let base = samples.baseAddress else { return 0 }
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        let amount = min(samples.count, capacity - count)
        var tail = (head + count) % capacity
        var done = 0
        while done < amount {
            let run = min(amount - done, capacity - tail)
            (storage + tail).update(from: base + done, count: run)
            done += run
            tail = (tail + run) % capacity
        }
        count += amount
        return amount
    }

    func read(into target: UnsafeMutablePointer<Float>, samples: Int) -> Int {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        let amount = min(samples, count)
        var done = 0
        while done < amount {
            let run = min(amount - done, capacity - head)
            (target + done).update(from: storage + head, count: run)
            done += run
            head = (head + run) % capacity
        }
        count -= amount
        return amount
    }
}

final class StreamTrack: @unchecked Sendable {
    let songId: String
    let channels: Int
    let sampleRate: Double
    private let stream: AudioStream
    private let ring: SampleRing
    private var lock = os_unfair_lock()
    private var played: Int64 = 0
    private var base: Double = 0
    private var pendingSeek: Double?
    private var seeking = false
    private var ended = false
    private var cancelled = false
    private var finished = false
    private var started = false
    private let scratch: UnsafeMutablePointer<Float>
    private let planes: [UnsafeMutablePointer<Float>]
    private let table: UnsafeMutablePointer<UnsafeMutablePointer<Float>>
    private static let chunkFrames = 4096
    private static let bufferSeconds = 12.0
    var onFinish: (@Sendable () -> Void)?

    init(songId: String, stream: AudioStream) {
        self.songId = songId
        self.stream = stream
        channels = max(Int(stream.channels()), 1)
        sampleRate = Double(stream.sampleRate())
        ring = SampleRing(capacity: Int(sampleRate * Self.bufferSeconds) * channels)
        scratch = UnsafeMutablePointer<Float>.allocate(capacity: Self.chunkFrames * channels)
        planes = (0..<min(channels, AudioDSP.maxChannels)).map { _ in
            UnsafeMutablePointer<Float>.allocate(capacity: Self.chunkFrames)
        }
        table = UnsafeMutablePointer<UnsafeMutablePointer<Float>>.allocate(capacity: AudioDSP.maxChannels)
        for (index, plane) in planes.enumerated() {
            table[index] = plane
        }
    }

    deinit {
        scratch.deallocate()
        for plane in planes {
            plane.deallocate()
        }
        table.deallocate()
    }

    func begin() {
        os_unfair_lock_lock(&lock)
        let first = !started
        started = true
        os_unfair_lock_unlock(&lock)
        guard first else { return }
        let thread = Thread { [self] in decodeLoop() }
        thread.name = "vleer-decode"
        thread.qualityOfService = .userInitiated
        thread.start()
    }

    func cancel() {
        os_unfair_lock_lock(&lock)
        cancelled = true
        os_unfair_lock_unlock(&lock)
    }

    var position: Double {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        if let pendingSeek {
            return pendingSeek
        }
        return base + Double(played) / sampleRate
    }

    var bufferedSeconds: Double {
        Double(ring.available / channels) / sampleRate
    }

    func seek(to seconds: Double) {
        os_unfair_lock_lock(&lock)
        pendingSeek = seconds
        seeking = true
        finished = false
        os_unfair_lock_unlock(&lock)
    }

    private func decodeLoop() {
        let chunk = UInt32(Self.chunkFrames * channels)
        var pending: [Float] = []
        var offset = 0
        while true {
            os_unfair_lock_lock(&lock)
            let stop = cancelled
            let target = pendingSeek
            let done = ended
            os_unfair_lock_unlock(&lock)
            if stop {
                return
            }
            if let target {
                ring.clear()
                pending = []
                offset = 0
                let landed = stream.seek(seconds: target)
                ring.clear()
                os_unfair_lock_lock(&lock)
                if pendingSeek == target {
                    pendingSeek = nil
                    seeking = false
                    base = landed ? target : base + Double(played) / sampleRate
                    played = 0
                    ended = false
                }
                os_unfair_lock_unlock(&lock)
                continue
            }
            if offset >= pending.count {
                if done {
                    Thread.sleep(forTimeInterval: 0.02)
                    continue
                }
                pending = stream.read(maxSamples: chunk)
                offset = 0
                if pending.isEmpty {
                    os_unfair_lock_lock(&lock)
                    if pendingSeek == nil {
                        ended = true
                    }
                    os_unfair_lock_unlock(&lock)
                    continue
                }
            }
            let written = pending.withUnsafeBufferPointer { buffer in
                ring.write(UnsafeBufferPointer(rebasing: buffer[offset...]))
            }
            offset += written
            if written == 0 {
                Thread.sleep(forTimeInterval: 0.01)
            }
        }
    }

    func render(_ buffers: UnsafeMutableAudioBufferListPointer, frames: Int, dsp: AudioDSP) {
        for buffer in buffers {
            if let data = buffer.mData {
                memset(data, 0, Int(buffer.mDataByteSize))
            }
        }
        os_unfair_lock_lock(&lock)
        let silent = seeking || cancelled
        let isEnded = ended
        os_unfair_lock_unlock(&lock)
        guard !silent else { return }
        var filled = 0
        while filled < frames {
            let want = min(frames - filled, Self.chunkFrames)
            let got = ring.read(into: scratch, samples: want * channels) / channels
            if got == 0 {
                break
            }
            for channel in 0..<planes.count {
                let plane = planes[channel]
                for frame in 0..<got {
                    plane[frame] = scratch[frame * channels + channel]
                }
            }
            os_unfair_lock_lock(&lock)
            let time = base + Double(played) / sampleRate
            played += Int64(got)
            os_unfair_lock_unlock(&lock)
            dsp.process(channels: table, channelCount: planes.count, frames: got, time: time)
            var index = 0
            for buffer in buffers {
                guard let data = buffer.mData?.assumingMemoryBound(to: Float.self) else { continue }
                let source = planes[min(index, planes.count - 1)]
                (data + filled).update(from: source, count: got)
                index += 1
            }
            filled += got
        }
        if filled < frames, isEnded, ring.available == 0 {
            os_unfair_lock_lock(&lock)
            let notify = !finished
            finished = true
            os_unfair_lock_unlock(&lock)
            if notify {
                onFinish?()
            }
        }
    }
}

final class TrackSlot: @unchecked Sendable {
    private var lock = os_unfair_lock()
    private var track: StreamTrack?

    func set(_ value: StreamTrack?) {
        os_unfair_lock_lock(&lock)
        track = value
        os_unfair_lock_unlock(&lock)
    }

    func get() -> StreamTrack? {
        os_unfair_lock_lock(&lock)
        defer { os_unfair_lock_unlock(&lock) }
        return track
    }
}

@MainActor
final class StreamEngine {
    private let engine = AVAudioEngine()
    private var node: AVAudioSourceNode?
    private var format: AVAudioFormat?
    private let slot = TrackSlot()
    private let dsp: AudioDSP
    private var wantsRunning = false
    private var observer: NSObjectProtocol?

    init(dsp: AudioDSP) {
        self.dsp = dsp
        observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange,
            object: engine,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.restartIfNeeded()
            }
        }
    }

    var track: StreamTrack? {
        slot.get()
    }

    func load(_ track: StreamTrack, playing: Bool) {
        slot.get()?.cancel()
        let wanted = AVAudioFormat(standardFormatWithSampleRate: track.sampleRate, channels: AVAudioChannelCount(min(track.channels, 2)))
        if let wanted, format != wanted {
            rebuild(format: wanted, sampleRate: track.sampleRate)
        }
        dsp.prepare(sampleRate: track.sampleRate)
        slot.set(track)
        track.begin()
        if playing {
            play()
        }
    }

    func clear() {
        slot.get()?.cancel()
        slot.set(nil)
        pause()
    }

    func play() {
        wantsRunning = true
        guard !engine.isRunning else { return }
        do {
            try engine.start()
        } catch {
            Diagnostics.write("engine start failed \(error.localizedDescription)")
        }
    }

    func pause() {
        wantsRunning = false
        engine.pause()
    }

    private func restartIfNeeded() {
        guard wantsRunning, !engine.isRunning else { return }
        try? engine.start()
    }

    private func rebuild(format wanted: AVAudioFormat, sampleRate: Double) {
        let running = engine.isRunning
        engine.stop()
        if let node {
            engine.detach(node)
        }
        try? AVAudioSession.sharedInstance().setPreferredSampleRate(sampleRate)
        let slot = slot
        let dsp = dsp
        let created = AVAudioSourceNode(format: wanted) { _, _, frameCount, audioBufferList -> OSStatus in
            let buffers = UnsafeMutableAudioBufferListPointer(audioBufferList)
            guard let track = slot.get() else {
                for buffer in buffers {
                    if let data = buffer.mData {
                        memset(data, 0, Int(buffer.mDataByteSize))
                    }
                }
                return noErr
            }
            track.render(buffers, frames: Int(frameCount), dsp: dsp)
            return noErr
        }
        engine.attach(created)
        engine.connect(created, to: engine.mainMixerNode, format: wanted)
        engine.prepare()
        node = created
        format = wanted
        if running {
            try? engine.start()
        }
    }
}
