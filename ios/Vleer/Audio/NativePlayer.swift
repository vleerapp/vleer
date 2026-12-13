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

    private static let preciseTimingLimitMs = 15 * 60 * 1000
    @ObservationIgnored private var sampleCount = 0
    @ObservationIgnored private(set) var dsp = AudioDSP()
    @ObservationIgnored private let core: VleerCore
    @ObservationIgnored private let player = AVQueuePlayer()
    @ObservationIgnored private let nowPlaying = NowPlayingCenter()
    @ObservationIgnored private var observers: [NSObjectProtocol] = []
    @ObservationIgnored private var timeObserver: Any?
    @ObservationIgnored private var statusObservation: NSKeyValueObservation?
    @ObservationIgnored private var loadGeneration = 0
    @ObservationIgnored private var lufs: Float?
    @ObservationIgnored private var prefetched: Prefetched?
    @ObservationIgnored private var currentIsRemote = false
    @ObservationIgnored private(set) var scrubbing = false
    @ObservationIgnored private var seekTarget: Double?
    @ObservationIgnored private var seekInFlight = false
    @ObservationIgnored private var fallback: (song: SongInfo, url: URL, source: PlaybackSource)?
    @ObservationIgnored private var directUntil = Date.distantPast
    private static let proxyPatience: Duration = .seconds(20)
    private static let directMemory: TimeInterval = 300

    private struct Prefetched {
        let song: SongInfo
        let item: AVPlayerItem
        let source: PlaybackSource
        let dsp: AudioDSP
    }

    init(core: VleerCore) {
        self.core = core
        player.automaticallyWaitsToMinimizeStalling = false
        applyEqualizer()
        installTimeObserver()
        installEndObserver()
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
        let settings = equalizerSettings()
        dsp.configure(settings: settings)
        prefetched?.dsp.configure(settings: settings)
    }

    private func equalizerSettings() -> EqualizerSettings {
        let info = core.equalizer()
        return EqualizerSettings(
            enabled: info.enabled,
            frequencies: info.frequencies.map(Double.init),
            gains: info.gains.map(Double.init),
            qValues: info.qValues.map(Double.init)
        )
    }

    private func attachDSP(to item: AVPlayerItem, lufs: Float?) -> AudioDSP {
        let dsp = AudioDSP()
        dsp.configure(settings: equalizerSettings())
        dsp.setNormalization(Self.gain(for: lufs), immediately: true)
        Task { await AudioTap.attach(to: item, dsp: dsp) }
        return dsp
    }

    func cancelScrub() {
        scrubbing = false
        let seconds = player.currentTime().seconds
        if seconds.isFinite {
            position = seconds
        }
    }

    var audioTime: Double {
        player.currentTime().seconds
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
        guard current != nil else { return }
        player.play()
        isPlaying = true
        log(.resume)
        report()
        nowPlaying.update(position: position, isPlaying: true)
    }

    func pause() {
        guard isPlaying else { return }
        player.pause()
        isPlaying = false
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
        guard current != nil else { return }
        let target = max(0, min(seconds, duration > 0 ? duration : seconds))
        position = target
        seekTarget = target
        performSeek()
        log(.seek)
        report()
        nowPlaying.update(position: target, isPlaying: isPlaying)
    }

    func scrub(to seconds: Double) {
        scrubbing = true
        position = max(0, seconds)
    }

    var livePosition: Double {
        if scrubbing || seekTarget != nil || isLoading {
            return position
        }
        let seconds = player.currentTime().seconds
        return seconds.isFinite ? seconds : position
    }

    private func performSeek() {
        guard let target = seekTarget, !seekInFlight, !isLoading else { return }
        seekInFlight = true
        let generation = loadGeneration
        Diagnostics.write(String(format: "seek begin target=%.3f current=%.3f remote=%d", target, player.currentTime().seconds, currentIsRemote ? 1 : 0))
        dsp.resetState()
        player.seek(
            to: CMTime(seconds: target, preferredTimescale: 600),
            toleranceBefore: .zero,
            toleranceAfter: .zero
        ) { [weak self] finished in
            Task { @MainActor [weak self] in
                Diagnostics.write(String(format: "seek end finished=%d target=%.3f current=%.3f", finished ? 1 : 0, target, self?.player.currentTime().seconds ?? -1))
                self?.seekFinished(target, generation: generation)
            }
        }
    }

    private func seekFinished(_ target: Double, generation: Int) {
        guard generation == loadGeneration else { return }
        seekInFlight = false
        if seekTarget != target {
            performSeek()
            return
        }
        seekTarget = nil
        if isPlaying {
            player.play()
        }
    }

    private func resetSeek() {
        scrubbing = false
        seekTarget = nil
        seekInFlight = false
    }

    private func report() {
        core.reportPlayback(songId: current?.id, position: position, paused: !isPlaying || isLoading)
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
        lufs = source.lufs
        dsp.setNormalization(Self.gain(for: lufs))
    }

    private func stopPlayback() {
        loadGeneration += 1
        player.pause()
        player.removeAllItems()
        prefetched = nil
        current = nil
        audioInfo = nil
        isPlaying = false
        isLoading = false
        position = 0
        resetSeek()
        report()
        nowPlaying.clear()
    }

    private func load(_ song: SongInfo, logging: Bool) {
        loadGeneration += 1
        let generation = loadGeneration
        current = song
        position = 0
        failure = nil
        audioInfo = nil
        isFavorite = core.songFavorite(songId: song.id)
        isLoading = true
        isPlaying = true
        resetSeek()
        report()
        nowPlaying.show(song: song, core: core)

        if let ready = prefetched, ready.song.id == song.id {
            prefetched = nil
            activate(item: ready.item, song: song, source: ready.source, generation: generation, logging: logging, attached: ready.dsp)
            return
        }
        discardPrefetch()

        let core = core
        Task {
            let result = await Task.detached { () -> Result<PlaybackSource, Error> in
                Result { try core.playbackSource(songId: song.id) }
            }.value
            guard generation == loadGeneration else { return }
            switch result {
            case .success(let loaded):
                let source = preferred(loaded)
                guard let url = URL(string: source.url) else {
                    fail("This song has no playable address")
                    return
                }
                activate(item: Self.item(url, of: song), song: song, source: source, generation: generation, logging: logging)
            case .failure(let error):
                if case VleerError.Failed(let message) = error {
                    fail(message)
                } else {
                    fail(error.localizedDescription)
                }
            }
        }
    }

    private func preferred(_ source: PlaybackSource) -> PlaybackSource {
        guard source.isRemote, let direct = source.fallbackUrl, Date() < directUntil else { return source }
        return PlaybackSource(url: direct, fallbackUrl: nil, lufs: source.lufs, isRemote: true, info: source.info)
    }

    private func switchToDirect(generation: Int) -> Bool {
        guard generation == loadGeneration, let retry = fallback, retry.song.id == current?.id else { return false }
        fallback = nil
        directUntil = Date().addingTimeInterval(Self.directMemory)
        discardPrefetch()
        let resume = position
        Diagnostics.write("switch to direct resume=\(resume)")
        isLoading = true
        resetSeek()
        if resume > 1 {
            seekTarget = resume
        }
        let direct = PlaybackSource(url: retry.url.absoluteString, fallbackUrl: nil, lufs: retry.source.lufs, isRemote: true, info: retry.source.info)
        loadGeneration += 1
        activate(item: Self.item(retry.url, of: retry.song), song: retry.song, source: direct, generation: loadGeneration, logging: false)
        return true
    }

    private func activate(item: AVPlayerItem, song: SongInfo, source: PlaybackSource, generation: Int, logging: Bool, attached: AudioDSP? = nil) {
        Diagnostics.write("activate url=\(URL(string: source.url)?.host ?? "file") remote=\(source.isRemote ? 1 : 0) hasFallback=\(source.fallbackUrl != nil ? 1 : 0)")
        lufs = source.lufs
        audioInfo = source.info
        currentIsRemote = source.isRemote
        fallback = source.fallbackUrl.flatMap { URL(string: $0) }.map { (song, $0, source) }
        dsp = attached ?? attachDSP(to: item, lufs: source.lufs)
        matchSampleRate(of: item, generation: generation)

        statusObservation = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
            Task { @MainActor [weak self] in
                self?.itemStatusChanged(item, generation: generation)
            }
        }
        if player.currentItem !== item {
            player.removeAllItems()
            player.insert(item, after: nil)
        }
        if isPlaying {
            player.play()
        } else {
            player.pause()
        }

        if fallback != nil {
            Task { @MainActor [weak self, weak item] in
                try? await Task.sleep(for: Self.proxyPatience)
                guard let self, let item, generation == self.loadGeneration, item.status != .readyToPlay else { return }
                _ = self.switchToDirect(generation: generation)
            }
        }

        if logging {
            core.logEvent(kind: .play, songId: song.id, positionMs: 0)
        }
        if source.isRemote && source.lufs == nil {
            let core = core
            Task {
                try? await Task.sleep(for: .seconds(20))
                guard generation == loadGeneration else { return }
                core.measureLoudness(songId: song.id)
            }
        }
        nowPlaying.update(position: 0, isPlaying: isPlaying)
    }

    private func itemStatusChanged(_ item: AVPlayerItem, generation: Int) {
        guard generation == loadGeneration else { return }
        switch item.status {
        case .readyToPlay:
            isLoading = false
            performSeek()
            prefetchNext(generation: generation)
        case .failed:
            let error = item.error as NSError?
            Diagnostics.write("item failed code=\(error?.code ?? 0) \(error?.localizedDescription ?? "-") position=\(position)")
            NSLog("[vleer] item failed domain=%@ code=%ld desc=%@ underlying=%@", error?.domain ?? "-", error?.code ?? 0, error?.localizedDescription ?? "-", String(describing: error?.userInfo[NSUnderlyingErrorKey]))
            for event in item.errorLog()?.events ?? [] {
                NSLog("[vleer] errorlog status=%ld domain=%@ comment=%@ uri=%@", event.errorStatusCode, event.errorDomain, event.errorComment ?? "-", event.uri ?? "-")
            }
            if switchToDirect(generation: generation) {
                return
            }
            directUntil = .distantPast
            fail(item.error?.localizedDescription ?? "Playback failed")
        default:
            break
        }
    }

    func queueChanged() {
        guard current != nil else { return }
        discardPrefetch()
        prefetchNext(generation: loadGeneration)
    }

    private func discardPrefetch() {
        if let stale = prefetched {
            player.remove(stale.item)
            prefetched = nil
        }
    }

    private func prefetchNext(generation: Int) {
        guard prefetched == nil else { return }
        let core = core
        Task {
            let next = await Task.detached { () -> (SongInfo, PlaybackSource)? in
                guard let song = core.queuePeekNext(), let source = try? core.playbackSource(songId: song.id) else {
                    return nil
                }
                return (song, source)
            }.value
            guard generation == loadGeneration, prefetched == nil, let (song, loaded) = next else { return }
            let source = preferred(loaded)
            guard let url = URL(string: source.url) else { return }
            let item = Self.item(url, of: song)
            let dsp = attachDSP(to: item, lufs: source.lufs)
            player.insert(item, after: player.currentItem)
            prefetched = Prefetched(song: song, item: item, source: source, dsp: dsp)
        }
    }

    private func fail(_ message: String) {
        NSLog("[vleer] fail: %@", message)
        Diagnostics.write("fail \(message)")
        failure = message
        isLoading = false
        isPlaying = false
        report()
    }

    private func endCurrent() {
        guard let current else { return }
        core.logEvent(kind: .stop, songId: current.id, positionMs: Int64(position * 1000))
    }

    private func log(_ kind: EventKind) {
        guard let current else { return }
        core.logEvent(kind: kind, songId: current.id, positionMs: Int64(position * 1000))
    }

    private func installTimeObserver() {
        timeObserver = player.addPeriodicTimeObserver(
            forInterval: CMTime(seconds: 0.25, preferredTimescale: 600),
            queue: .main
        ) { [weak self] time in
            let seconds = time.seconds
            guard seconds.isFinite else { return }
            MainActor.assumeIsolated {
                guard let self, self.current != nil, !self.isLoading, !self.scrubbing, self.seekTarget == nil else { return }
                self.position = seconds
                self.sampleCount += 1
                if self.sampleCount % 12 == 0 {
                    Diagnostics.write(String(format: "sample position=%.3f rate=%.1f status=%d", seconds, self.player.rate, self.player.timeControlStatus.rawValue))
                }
                self.report()
            }
        }
    }

    private func installEndObserver() {
        let token = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemDidPlayToEndTime,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.songEnded()
            }
        }
        observers.append(token)
    }

    private func songEnded() {
        endCurrent()
        if let next = core.queueAdvanceAuto() {
            start(next)
        } else {
            isPlaying = false
            report()
            nowPlaying.update(position: duration, isPlaying: false)
        }
    }

    private func matchSampleRate(of item: AVPlayerItem, generation: Int) {
        Task {
            guard let track = try? await item.asset.loadTracks(withMediaType: .audio).first,
                  let format = try? await track.load(.formatDescriptions).first,
                  let description = CMAudioFormatDescriptionGetStreamBasicDescription(format),
                  generation == loadGeneration
            else { return }
            try? AVAudioSession.sharedInstance().setPreferredSampleRate(description.pointee.mSampleRate)
        }
    }

    private static func item(_ url: URL, of song: SongInfo) -> AVPlayerItem {
        let precise = (url.isFileURL || url.host == "127.0.0.1") && song.durationMs < preciseTimingLimitMs
        return AVPlayerItem(asset: AVURLAsset(url: url, options: [AVURLAssetPreferPreciseDurationAndTimingKey: precise]))
    }

    private static func gain(for lufs: Float?) -> Float {
        guard let lufs else { return 1 }
        let decibels = min(max(-14 - lufs, -12), 0)
        return powf(10, decibels / 20)
    }
}
