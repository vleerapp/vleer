import CoreGraphics
import Foundation
import Observation
import SwiftUI
import VleerKit

@MainActor
@Observable
final class Engine {
    let core: VleerCore
    let player: NativePlayer
    let volume = SystemVolume()
    private(set) var libraryVersion = 0
    private(set) var homeVersion = 0
    private(set) var coversVersion = 0
    private(set) var serversVersion = 0
    private(set) var queueVersion = 0
    private(set) var searchFocusRequest = 0
    private(set) var shuffleOn = false
    private(set) var repeatMode = RepeatMode.off
    var playerMounted = false
    var accessoryHidden = false
    var playerQueueMode = false
    var miniBarFrame = CGRect.zero
    var miniCoverFrame = CGRect.zero
    var selectedTab = AppTab.home
    var paths: [AppTab: NavigationPath] = [:]

    private let relay = EventRelay()
    @ObservationIgnored private var rankCache: (version: Int, ranks: [String: Int])?
    @ObservationIgnored private var dateCache: (version: Int, dates: [String: String])?

    init() throws {
        AudioSession.activate()
        let directories = AppDirectories.standard()
        let core = try VleerCore(
            dataDir: directories.data.path,
            configDir: directories.config.path,
            cacheDir: directories.cache.path,
            listener: relay
        )
        self.core = core
        self.player = NativePlayer(core: core)
        relay.engine = self
        refreshModes()
        AudioSession.observeInterruptions(player: player)
    }

    func handle(_ event: CoreEvent) {
        switch event {
        case .libraryChanged: libraryVersion += 1
        case .homeChanged: homeVersion += 1
        case .coversChanged: coversVersion += 1
        case .serversChanged: serversVersion += 1
        case .queueChanged:
            queueVersion += 1
            refreshModes()
            player.queueChanged()
        case .loudnessChanged: player.normalizationChanged()
        }
    }

    func play(_ songs: [SongInfo], startingAt index: Int) {
        player.start(core.queueSet(songIds: songs.map(\.id), startIndex: UInt32(index)))
    }

    func shuffle(_ songs: [SongInfo]) {
        player.start(core.queueSetShuffled(songIds: songs.map(\.id)))
    }

    func addedRanks() async -> [String: Int] {
        let version = libraryVersion
        if let cache = rankCache, cache.version == version {
            return cache.ranks
        }
        let core = core
        let ranks = await Task.detached { () -> [String: Int] in
            let entries = (try? core.libraryRecent(limit: 1_000_000)) ?? []
            var map = [String: Int](minimumCapacity: entries.count)
            for (index, entry) in entries.enumerated() {
                map[entry.id] = index
            }
            return map
        }.value
        rankCache = (version, ranks)
        return ranks
    }

    func songDates() async -> [String: String] {
        let version = libraryVersion
        if let cache = dateCache, cache.version == version {
            return cache.dates
        }
        let core = core
        let dates = await Task.detached { () -> [String: String] in
            let entries = (try? core.songDates()) ?? []
            return Dictionary(entries.map { ($0.id, $0.date) }, uniquingKeysWith: { first, _ in first })
        }.value
        dateCache = (version, dates)
        return dates
    }

    func playLibrary(shuffled: Bool, order: SongOrder = .default) {
        let core = core
        Task {
            let songs = (try? await Task.detached {
                try core.songs(query: nil, order: order, ascending: true, offset: 0, limit: 20000)
            }.value) ?? []
            if shuffled {
                shuffle(songs)
            } else {
                play(songs, startingAt: 0)
            }
        }
    }

    func pathBinding(_ tab: AppTab) -> Binding<NavigationPath> {
        Binding(
            get: { self.paths[tab] ?? NavigationPath() },
            set: { self.paths[tab] = $0 }
        )
    }

    func push<Value: Hashable>(_ value: Value) {
        var path = paths[selectedTab] ?? NavigationPath()
        path.append(value)
        paths[selectedTab] = path
    }

    func pop() {
        guard var path = paths[selectedTab], !path.isEmpty else { return }
        path.removeLast()
        paths[selectedTab] = path
    }

    func requestSearchFocus() {
        searchFocusRequest += 1
    }

    func toggleShuffle() {
        core.setShuffle(shuffle: !shuffleOn)
    }

    func cycleRepeat() {
        core.cycleRepeat()
    }

    private func refreshModes() {
        let modes = core.queueModes()
        shuffleOn = modes.shuffle
        repeatMode = modes.repeat
    }

    func playNext(_ songs: [SongInfo]) {
        core.queueSongsNext(songIds: songs.map(\.id))
    }

    func addToQueue(_ songs: [SongInfo]) {
        core.queueSongsLast(songIds: songs.map(\.id))
    }
}

final class EventRelay: CoreListener, @unchecked Sendable {
    weak var engine: Engine?

    func onEvent(event: CoreEvent) {
        Task { @MainActor [weak self] in
            self?.engine?.handle(event)
        }
    }
}
