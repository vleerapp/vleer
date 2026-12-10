import AVFoundation
import Foundation
import Observation
import VleerKit

@MainActor
@Observable
final class NativePlayer {
    private(set) var current: SongInfo?
    private(set) var isPlaying = false
    private(set) var isLoading = false
    private(set) var position: Double = 0
    private(set) var failure: String?
    private(set) var isFavorite = false

    var duration: Double {
        Double(current?.durationMs ?? 0) / 1000
    }

    @ObservationIgnored let dsp = AudioDSP()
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
    @ObservationIgnored private var fallback: (song: SongInfo, url: URL, source: PlaybackSource)?

    private struct Prefetched {
        let song: SongInfo
        let item: AVPlayerItem
        let source: PlaybackSource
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
        nowPlaying.update(position: position, isPlaying: true)
    }

    func pause() {
        guard isPlaying else { return }
        player.pause()
        isPlaying = false
        log(.pause)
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
        let target = max(0, min(seconds, duration > 0 ? duration : seconds))
        position = target
        let tolerance = currentIsRemote ? CMTime.positiveInfinity : CMTime.zero
        player.seek(
            to: CMTime(seconds: target, preferredTimescale: 600),
            toleranceBefore: tolerance,
            toleranceAfter: tolerance
        )
        dsp.resetState()
        log(.seek)
        nowPlaying.update(position: target, isPlaying: isPlaying)
    }

    func scrub(to seconds: Double) {
        position = max(0, seconds)
    }

    func bands() -> [Float] {
        dsp.spectrum.bands()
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
        isPlaying = false
        isLoading = false
        position = 0
        nowPlaying.clear()
    }

    private func load(_ song: SongInfo, logging: Bool) {
        loadGeneration += 1
        let generation = loadGeneration
        current = song
        position = 0
        failure = nil
        isFavorite = core.songFavorite(songId: song.id)
        isLoading = true
        isPlaying = true
        nowPlaying.show(song: song, core: core)

        if let ready = prefetched, ready.song.id == song.id {
            prefetched = nil
            activate(item: ready.item, song: song, source: ready.source, generation: generation, logging: logging)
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
            case .success(let source):
                guard let url = URL(string: source.url) else {
                    fail("This song has no playable address")
                    return
                }
                activate(item: AVPlayerItem(url: url), song: song, source: source, generation: generation, logging: logging)
            case .failure(let error):
                if case VleerError.Failed(let message) = error {
                    fail(message)
                } else {
                    fail(error.localizedDescription)
                }
            }
        }
    }

    private func activate(item: AVPlayerItem, song: SongInfo, source: PlaybackSource, generation: Int, logging: Bool) {
        lufs = source.lufs
        currentIsRemote = source.isRemote
        fallback = source.fallbackUrl.flatMap { URL(string: $0) }.map { (song, $0, source) }
        dsp.setNormalization(Self.gain(for: source.lufs), immediately: true)
        dsp.resetState()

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
        Task { await AudioTap.attach(to: item, dsp: dsp) }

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
            prefetchNext(generation: generation)
        case .failed:
            if let retry = fallback, retry.song.id == current?.id {
                fallback = nil
                discardPrefetch()
                let direct = PlaybackSource(url: retry.url.absoluteString, fallbackUrl: nil, lufs: retry.source.lufs, isRemote: true)
                activate(item: AVPlayerItem(url: retry.url), song: retry.song, source: direct, generation: generation, logging: false)
                return
            }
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
            guard generation == loadGeneration, prefetched == nil, let (song, source) = next,
                  let url = URL(string: source.url) else { return }
            let item = AVPlayerItem(url: url)
            player.insert(item, after: player.currentItem)
            prefetched = Prefetched(song: song, item: item, source: source)
        }
    }

    private func fail(_ message: String) {
        failure = message
        isLoading = false
        isPlaying = false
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
                guard let self, self.current != nil, !self.isLoading else { return }
                self.position = seconds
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
            nowPlaying.update(position: duration, isPlaying: false)
        }
    }

    private static func gain(for lufs: Float?) -> Float {
        guard let lufs else { return 1 }
        let decibels = min(max(-14 - lufs, -12), 12)
        return powf(10, decibels / 20)
    }
}
