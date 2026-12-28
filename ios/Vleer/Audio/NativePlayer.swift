import AVFoundation
import Foundation
import Observation
import VleerKit

enum Diagnostics {
    static func write(_ line: String) {
        let stamp = String(format: "%.3f", Date().timeIntervalSinceReferenceDate)
        guard let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.appendingPathComponent("diag.txt"),
              let data = "\(stamp) \(line)\n".data(using: .utf8)
        else { return }
        if let handle = try? FileHandle(forWritingTo: url) {
            handle.seekToEndOfFile()
            handle.write(data)
            try? handle.close()
        } else {
            try? data.write(to: url)
        }
    }
}

@MainActor
@Observable
final class NativePlayer {
    private(set) var current: SongInfo?
    private(set) var isPlaying = false
    private(set) var isLoading = false
    private(set) var position: Double = 0
    private(set) var failure: String?
    private(set) var isFavorite = false
    private(set) var audioInfo: AudioInfo?

    var duration: Double {
        Double(current?.durationMs ?? 0) / 1000
    }

    @ObservationIgnored let dsp = AudioDSP()
    @ObservationIgnored var onFailure: ((String) -> Void)?
    @ObservationIgnored private let core: VleerCore
    @ObservationIgnored private let output: StreamEngine
    @ObservationIgnored private let nowPlaying = NowPlayingCenter()
    @ObservationIgnored private var ticker: Timer?
    @ObservationIgnored private var loadGeneration = 0
    @ObservationIgnored private var gain: Float = 1
    @ObservationIgnored private var prefetched: Prepared?
    @ObservationIgnored private var remoteTrack = false
    @ObservationIgnored private(set) var scrubbing = false
    private static let prefetchDelay: Duration = .seconds(6)

    private struct Prepared: @unchecked Sendable {
        let song: SongInfo
        let track: StreamTrack
        let info: AudioInfo
        let gain: Float
        let remote: Bool
    }

    init(core: VleerCore) {
        self.core = core
        output = StreamEngine(dsp: dsp)
        applyEqualizer()
        installTicker()
        nowPlaying.install(
            handlers: .init(
                play: { [weak self] in self?.play() },
                pause: { [weak self] in self?.pause() },
                toggle: { [weak self] in self?.togglePlayPause() },
                next: { [weak self] in self?.next() },
                previous: { [weak self] in self?.previous() },
                seek: { [weak self] seconds in self?.seek(to: seconds) }
            )
        )
    }

    func applyEqualizer() {
        let info = core.equalizer()
        dsp.configure(
            settings: EqualizerSettings(
                enabled: info.enabled,
                frequencies: info.frequencies.map(Double.init),
                gains: info.gains.map(Double.init),
                qValues: info.qValues.map(Double.init)
            )
        )
    }

    func cancelScrub() {
        scrubbing = false
        position = audioTime
    }

    var audioTime: Double {
        output.track?.position ?? position
    }

    func start(_ song: SongInfo?, logging: Bool = true) {
        guard let song else {
            stopPlayback()
            return
        }
        load(song, logging: logging)
    }

    func togglePlayPause() {
        isPlaying ? pause() : play()
    }

    func play() {
        guard let current else { return }
        if output.track == nil, !isLoading, failure != nil {
            load(current, logging: position == 0, from: position)
            return
        }
        output.play()
        isPlaying = true
        log(.resume)
        report()
        nowPlaying.update(position: position, isPlaying: true)
    }

    func pause() {
        guard isPlaying else { return }
        output.pause()
        isPlaying = false
        position = audioTime
        log(.pause)
        report()
        nowPlaying.update(position: position, isPlaying: false)
    }

    func next() {
        endCurrent()
        start(core.queueAdvanceManual())
    }

    func previous() {
        if position > 3 {
            seek(to: 0)
            return
        }
        endCurrent()
        start(core.queueBackManual())
    }

    func jump(to index: Int) {
        endCurrent()
        start(core.queueJump(index: UInt32(index)))
    }

    func seek(to seconds: Double) {
        scrubbing = false
        let target = max(0, min(seconds, duration > 0 ? duration : seconds))
        guard current != nil, let track = output.track else {
            if failure != nil {
                position = target
            }
            return
        }
        position = target
        dsp.resetState()
        track.seek(to: target)
        log(.seek)
        report()
        nowPlaying.update(position: target, isPlaying: isPlaying)
    }

    func scrub(to seconds: Double) {
        scrubbing = true
        position = max(0, seconds)
    }

    var livePosition: Double {
        if scrubbing || isLoading {
            return position
        }
        return audioTime
    }

    func bands() -> [Float] {
        dsp.spectrum.bands(at: audioTime)
    }

    func toggleFavorite() {
        guard let current else { return }
        isFavorite.toggle()
        try? core.setSongFavorite(songId: current.id, favorite: isFavorite)
    }

    func normalizationChanged() {
        guard let current, let source = try? core.playbackSource(songId: current.id) else { return }
        gain = source.gain
        dsp.setNormalization(gain)
    }

    func queueChanged() {
        guard current != nil else { return }
        discardPrefetch()
        schedulePrefetch(generation: loadGeneration)
    }

    private func report() {
        core.reportPlayback(songId: current?.id, position: position, paused: !isPlaying || isLoading)
    }

    private func stopPlayback() {
        loadGeneration += 1
        output.clear()
        discardPrefetch()
        current = nil
        audioInfo = nil
        isPlaying = false
        isLoading = false
        position = 0
        scrubbing = false
        report()
        nowPlaying.clear()
    }

    private func load(_ song: SongInfo, logging: Bool, from start: Double = 0) {
        loadGeneration += 1
        let generation = loadGeneration
        current = song
        position = start
        failure = nil
        audioInfo = nil
        scrubbing = false
        isFavorite = core.songFavorite(songId: song.id)
        isLoading = true
        isPlaying = true
        report()
        nowPlaying.show(song: song, core: core)

        if let ready = prefetched, ready.song.id == song.id {
            prefetched = nil
            activate(ready, generation: generation, logging: logging, from: start)
            return
        }
        discardPrefetch()
        output.clear()

        let core = core
        Task {
            let result = await Task.detached { () -> Result<Prepared, Error> in
                Result { try Self.prepare(song, core: core) }
            }.value
            guard generation == loadGeneration else {
                if case .success(let prepared) = result {
                    prepared.track.cancel()
                }
                return
            }
            switch result {
            case .success(let prepared):
                activate(prepared, generation: generation, logging: logging, from: start)
            case .failure(let error):
                if case VleerError.Failed(let message) = error {
                    fail(message)
                } else {
                    fail(error.localizedDescription)
                }
            }
        }
    }

    nonisolated private static func prepare(_ song: SongInfo, core: VleerCore) throws -> Prepared {
        let source = try core.playbackSource(songId: song.id)
        let stream = try core.openStream(songId: song.id)
        return Prepared(song: song, track: StreamTrack(songId: song.id, stream: stream), info: stream.info(), gain: source.gain, remote: source.isRemote)
    }

    private func activate(_ prepared: Prepared, generation: Int, logging: Bool, from start: Double) {
        gain = prepared.gain
        remoteTrack = prepared.remote
        audioInfo = prepared.info
        dsp.setNormalization(prepared.gain, immediately: true)
        dsp.resetState()
        let track = prepared.track
        track.onFinish = { [weak self, weak track] in
            Task { @MainActor [weak self] in
                guard let self, let track, self.output.track === track else { return }
                self.trackEnded()
            }
        }
        if start > 0 {
            track.seek(to: start)
        }
        output.load(track, playing: isPlaying)
        isLoading = false
        if logging {
            core.logEvent(kind: .play, songId: prepared.song.id, positionMs: 0)
        } else if start > 0 {
            log(.resume)
        }
        nowPlaying.update(position: start, isPlaying: isPlaying)
        schedulePrefetch(generation: generation)
    }

    private func discardPrefetch() {
        prefetched?.track.cancel()
        prefetched = nil
    }

    private func schedulePrefetch(generation: Int) {
        Task { [weak self] in
            try? await Task.sleep(for: Self.prefetchDelay)
            guard let self, generation == self.loadGeneration else { return }
            self.prefetchNext(generation: generation)
        }
    }

    private func prefetchNext(generation: Int) {
        guard prefetched == nil else { return }
        let core = core
        Task {
            let next = await Task.detached { () -> Prepared? in
                guard let song = core.queuePeekNext() else { return nil }
                return try? Self.prepare(song, core: core)
            }.value
            guard let next else { return }
            guard generation == loadGeneration, prefetched == nil, core.queuePeekNext()?.id == next.song.id else {
                next.track.cancel()
                return
            }
            next.track.begin()
            prefetched = next
        }
    }

    private func fail(_ message: String) {
        NSLog("[vleer] fail: %@", message)
        Diagnostics.write("fail \(message)")
        failure = message
        isLoading = false
        isPlaying = false
        discardPrefetch()
        output.clear()
        report()
        nowPlaying.update(position: position, isPlaying: false)
        onFailure?(message)
    }

    private func endCurrent() {
        guard let current else { return }
        core.logEvent(kind: .stop, songId: current.id, positionMs: Int64(position * 1000))
    }

    private func log(_ kind: EventKind) {
        guard let current else { return }
        core.logEvent(kind: kind, songId: current.id, positionMs: Int64(position * 1000))
    }

    private func installTicker() {
        ticker = Timer.scheduledTimer(withTimeInterval: 0.25, repeats: true) { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self, self.current != nil, !self.isLoading, !self.scrubbing, let track = self.output.track else { return }
                self.position = track.position
                self.report()
            }
        }
    }

    private func trackEnded() {
        let reached = audioTime
        if remoteTrack, duration > 0, reached < duration - 10 {
            position = reached
            fail("The stream was interrupted. Press play to continue.")
            return
        }
        songEnded()
    }

    private func songEnded() {
        endCurrent()
        if let next = core.queueAdvanceAuto() {
            start(next)
        } else {
            isPlaying = false
            output.pause()
            report()
            nowPlaying.update(position: duration, isPlaying: false)
        }
    }
}
