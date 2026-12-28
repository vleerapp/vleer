import CoreGraphics
import Foundation
import Observation
import SwiftUI
import VleerKit

enum PlayerPanel {
    case cover
    case queue
    case lyrics
}

@MainActor
@Observable
final class Engine {
    let core: VleerCore
    let player: NativePlayer
    let volume = SystemVolume()
    let folders = LocalFolders()
    private(set) var libraryVersion = 0
    private(set) var coversVersion = 0
    private(set) var homeVersion = 0
    private(set) var serversVersion = 0
    private(set) var suggestVersion = 0
    private(set) var queueVersion = 0
    private(set) var downloadsVersion = 0
    private(set) var pendingDownloads: Set<String> = []
    private(set) var currentDownload: String?
    private(set) var downloadRatio: Double = 0
    private(set) var servers: [ServerInfo] = []
    private(set) var serverStates: [String: ServerState] = [:]
    private(set) var downloadUsage: DownloadUsage?
    private(set) var catalogSource: CatalogSource?
    private(set) var shelves: [CatalogShelf] = []
    var showsUnavailable = false
    @ObservationIgnored private var shelvedSource: String?
    @ObservationIgnored private var catalogCache: [String: any Sendable] = [:]
    @ObservationIgnored private var catalogRequests: [String: Task<any Sendable, Error>] = [:]
    @ObservationIgnored private var refreshingServers = false
    @ObservationIgnored private var downloadTracker: Task<Void, Never>?
    private(set) var appearance: AppearanceInfo
    private(set) var playerSession = 0
    var playlistPrompt: PlaylistPrompt?
    var coverPlaylist: String?
    var pickingCover = false
    private(set) var searchFocusRequest = 0
    private(set) var shuffleOn = false
    private(set) var repeatMode = RepeatMode.off
    var playerMounted = false
    var accessoryHidden = false
    var playerPanel = PlayerPanel.cover
    var sheetDragging = false
    var playerCoverSide: CGFloat = 0
    @ObservationIgnored var panelFrame = CGRect.zero
    @ObservationIgnored var queueAtTop = true
    @ObservationIgnored var lyricsAtTop = true
    var miniBarFrame = CGRect.zero
    var miniCoverFrame = CGRect.zero
    var miniInline = false
    private(set) var needsSetup = false
    var selectedTab = AppTab.home
    var paths: [AppTab: NavigationPath] = [:]
    var barItemsShown: Set<AppTab> = []

    private let relay = EventRelay()
    @ObservationIgnored private var rankCache: (version: Int, ranks: [String: Int])?
    @ObservationIgnored private var dateCache: (version: Int, dates: [String: String])?
    @ObservationIgnored private var pages: [String: Any] = [:]
    @ObservationIgnored private var lists: [String: Any] = [:]
    @ObservationIgnored private var listWarmer: Task<Void, Never>?
    @ObservationIgnored var menuCache = MenuCache()

    init() throws {
        AudioSession.activate()
        setApplePrompter(prompter: ApplePrompts.shared)
        let directories = AppDirectories.standard()
        let core = try VleerCore(
            dataDir: directories.data.path,
            configDir: directories.config.path,
            cacheDir: directories.cache.path,
            listener: relay
        )
        self.core = core
        self.appearance = core.appearance()
        self.player = NativePlayer(core: core)
        relay.engine = self
        player.onFailure = { [weak self] message in
            guard let self, self.core.isUnavailable(error: message) else { return }
            self.unavailable()
        }
        refreshModes()
        AudioSession.observeInterruptions(player: player)
        Self.excludeFromBackup(directories.data.appendingPathComponent("downloads", isDirectory: true))
        Self.excludeFromBackup(directories.data.appendingPathComponent("server-secrets.toml"))
        folders.restore(core: core)
        needsSetup = !UserDefaults.standard.bool(forKey: "setup.done")
            && ((try? core.servers()) ?? []).isEmpty
            && ((try? core.recentlyAdded(limit: 1)) ?? []).isEmpty
        core.rescan()
        BackgroundDownloads.shared.register(core: core)
        trackDownloads()
        warm()
        AutoTest.runIfRequested(engine: self)
        Task {
            await refreshServers()
            await refreshCatalogSource()
            await refreshDownloadUsage()
        }
    }

    func refreshCatalogSource() async {
        let core = core
        let source = await Task.detached { (try? core.catalogSource()) ?? nil }.value
        guard source != catalogSource else { return }
        if source?.id != catalogSource?.id {
            catalogCache = [:]
            shelves = []
            shelvedSource = nil
        }
        catalogSource = source
    }

    func loadShelves() async {
        guard let source = catalogSource?.id, shelvedSource != source else { return }
        let core = core
        guard let loaded = try? await Task.detached(operation: { try core.catalogShelves() }).value,
              source == catalogSource?.id
        else { return }
        shelves = loaded
        shelvedSource = source
    }

    private func catalogFetch<T: Sendable>(
        _ key: String,
        _ fetch: @escaping @Sendable (VleerCore) throws -> T
    ) async throws -> T {
        if let hit = catalogCache[key], let value = hit as? T {
            return value
        }
        let source = catalogSource?.id
        let requestKey = "\(source ?? ""):\(key)"
        let core = core
        let request: Task<any Sendable, Error>
        if let active = catalogRequests[requestKey] {
            request = active
        } else {
            let started = Task<any Sendable, Error> {
                try await Task.detached { try fetch(core) }.value
            }
            catalogRequests[requestKey] = started
            request = started
        }
        do {
            let result = try await request.value
            guard let value = result as? T else {
                throw CocoaError(.coderInvalidValue)
            }
            if source == catalogSource?.id {
                catalogCache[key] = value
            }
            catalogRequests[requestKey] = nil
            return value
        } catch {
            catalogRequests[requestKey] = nil
            Diagnostics.write("could not load from the catalog: \(error.localizedDescription)")
            throw error
        }
    }

    func catalogTracks(_ item: CatalogItem) async throws -> [CatalogItem] {
        try await catalogFetch("tracks:\(item.kind):\(item.id)") {
            try $0.catalogTracks(kind: item.kind, id: item.id)
        }
    }

    func catalogArtist(_ item: CatalogItem) async throws -> CatalogArtistPage {
        try await catalogFetch("artist:\(item.id)") { try $0.catalogArtist(artistId: item.id) }
    }

    func catalogResults(_ term: String) async throws -> [CatalogItem] {
        try await catalogFetch("search:\(term)") { try $0.catalogSearch(query: term) }
    }

    func libraryArtistPage(_ artistId: String) async -> CatalogArtistPage? {
        (try? await catalogFetch("library-artist:\(artistId)") {
            try $0.catalogLibraryArtist(artistId: artistId)
        }) ?? nil
    }

    func libraryAlbumPage(_ albumId: String) async -> CatalogAlbumPage? {
        (try? await catalogFetch("library-album:\(albumId)") {
            try $0.catalogLibraryAlbum(albumId: albumId)
        }) ?? nil
    }

    func artistReleases(_ artistId: String, page: CatalogArtistPage?) async -> ArtistReleases? {
        let core = core
        return await Task.detached { () -> ArtistReleases? in
            do {
                return try core.artistReleases(artistId: artistId, page: page)
            } catch {
                Diagnostics.write("could not add the missing releases: \(error.localizedDescription)")
                return try? core.artistReleases(artistId: artistId, page: nil)
            }
        }.value
    }

    func filledAlbum(_ albumId: String, page: CatalogAlbumPage) async -> [AlbumTrack]? {
        let core = core
        return await Task.detached { () -> [AlbumTrack]? in
            do {
                return try core.catalogFillAlbum(albumId: albumId, tracks: page.tracks)
            } catch {
                Diagnostics.write("could not fill the album: \(error.localizedDescription)")
                return nil
            }
        }.value
    }

    func matched(_ items: [CatalogItem]) async -> [AlbumTrack] {
        let core = core
        return await Task.detached { () -> [AlbumTrack] in
            let rows: [CatalogRow]
            do {
                rows = try core.catalogRows(found: items)
            } catch {
                Diagnostics.write("could not compare with the library: \(error.localizedDescription)")
                rows = items.map { CatalogRow(item: $0, song: nil) }
            }
            return rows.map { row in
                if let song = row.song {
                    return AlbumTrack.owned(song: song, onApple: true)
                }
                return AlbumTrack.missing(item: row.item)
            }
        }.value
    }

    func catalogOwned(_ item: CatalogItem) -> LibraryPage? {
        guard item.kind == .album || item.kind == .artist else { return nil }
        return (try? core.catalogOwned(item: item)) ?? nil
    }

    func openCatalog(_ item: CatalogItem) {
        if item.kind == .song || item.isStation {
            playCatalog(item)
        } else {
            Task {
                if item.kind == .artist {
                    _ = try? await catalogArtist(item)
                } else {
                    _ = try? await catalogTracks(item)
                }
            }
            push(item)
        }
    }

    func openAlbum(of song: CatalogItem, then: (() -> Void)? = nil) {
        let core = core
        Task {
            do {
                guard let album = try await Task.detached(operation: { try core.catalogSongAlbum(item: song) }).value
                else { return }
                openCatalog(album)
                then?()
            } catch {
                Diagnostics.write("could not look up the album: \(error.localizedDescription)")
            }
        }
    }

    func suggest(_ songId: String, _ wanted: Suggest?) {
        let core = core
        Task {
            await Task.detached { core.suggest(songId: songId, wanted: wanted) }.value
            suggestVersion += 1
        }
    }

    func openArtist(_ name: String, then: (() -> Void)? = nil) {
        if let artist = core.artistByName(name: name) {
            push(artist)
            then?()
            return
        }
        let core = core
        Task {
            do {
                guard let item = try await Task.detached(operation: { try core.catalogArtistNamed(name: name) }).value
                else { return }
                push(item)
                then?()
            } catch {
                Diagnostics.write("could not look up the artist: \(error.localizedDescription)")
            }
        }
    }

    func playCatalog(_ item: CatalogItem) {
        let core = core
        Task {
            let songs = (try? await Task.detached { try core.catalogPlayable(item: item) }.value) ?? []
            if songs.isEmpty {
                unavailable()
            } else {
                play(songs, startingAt: 0)
            }
        }
    }

    func unavailable() {
        showsUnavailable = true
    }

    func finishSetup() {
        UserDefaults.standard.set(true, forKey: "setup.done")
        needsSetup = false
    }

    func refreshServers() async {
        guard !refreshingServers else { return }
        refreshingServers = true
        defer { refreshingServers = false }
        let core = core
        let result = await Task.detached { () -> ([ServerInfo], [String: ServerState])? in
            guard let list = try? core.servers() else { return nil }
            var states: [String: ServerState] = [:]
            for server in list {
                states[server.id] = (try? core.serverState(serverId: server.id)) ?? nil
            }
            return (list, states)
        }.value
        guard let (list, states) = result else { return }
        if list != servers {
            servers = list
        }
        if states != serverStates {
            serverStates = states
        }
    }

    func refreshDownloadUsage() async {
        let core = core
        let usage = await Task.detached { core.downloadUsage() }.value
        if usage != downloadUsage {
            downloadUsage = usage
        }
    }

    private static func excludeFromBackup(_ url: URL) {
        var url = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? url.setResourceValues(values)
    }

    func enterForeground() {
        core.rescan()
        core.resumeDownloads()
        core.refreshServers()
        trackDownloads()
    }

    func download(_ kind: ItemKind, _ id: String) {
        core.download(kind: kind, id: id)
        trackDownloads()
    }

    func removeDownload(_ kind: ItemKind, _ id: String) {
        core.removeDownload(kind: kind, id: id)
        trackDownloads()
    }

    func downloadSongs(_ ids: [String]) {
        core.downloadSongs(songIds: ids)
        trackDownloads()
    }

    func removeSongDownloads(_ ids: [String]) {
        core.removeSongDownloads(songIds: ids)
        Task {
            try? await Task.sleep(for: .milliseconds(300))
            trackDownloads()
            downloadsVersion += 1
        }
    }

    func trackDownloads() {
        guard downloadTracker == nil else { return }
        let core = core
        downloadTracker = Task {
            while !Task.isCancelled {
                let activity = await Task.detached { core.downloadActivity() }.value
                let pending = Set(activity.pending)
                if pending != pendingDownloads {
                    pendingDownloads = pending
                    downloadsVersion += 1
                }
                if activity.current != currentDownload {
                    currentDownload = activity.current
                }
                if Double(activity.ratio) != downloadRatio {
                    downloadRatio = Double(activity.ratio)
                }
                if pending.isEmpty { break }
                BackgroundDownloads.shared.submit()
                try? await Task.sleep(for: .milliseconds(250))
            }
            downloadTracker = nil
        }
    }

    func openPlayer() {
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            accessoryHidden = true
        }
        playerSession += 1
        playerMounted = true
    }

    func setAppearance(_ change: (inout AppearanceInfo) -> Void) {
        change(&appearance)
        core.setAppearance(appearance: appearance)
    }

    func handle(_ event: CoreEvent) {
        switch event {
        case .libraryChanged:
            libraryVersion += 1
            warm()
        case .homeChanged: homeVersion += 1
        case .coversChanged: coversVersion += 1
        case .serversChanged:
            serversVersion += 1
            Task { await refreshCatalogSource() }
        case .queueChanged:
            queueVersion += 1
            refreshModes()
            player.queueChanged()
        case .loudnessChanged: player.normalizationChanged()
        case .downloadsChanged:
            downloadsVersion += 1
            trackDownloads()
        }
    }

    func play(_ songs: [SongInfo], startingAt index: Int) {
        player.start(core.queueSet(songIds: songs.map(\.id), startIndex: UInt32(index)))
    }

    func shuffle(_ songs: [SongInfo]) {
        player.start(core.queueSetShuffled(songIds: songs.map(\.id)))
    }

    func playTracks(_ tracks: [AlbumTrack], startingAt index: Int = 0, shuffled: Bool = false) {
        let core = core
        Task {
            let missing = tracks.compactMap(\.missingItem)
            let streamed: [SongInfo?] = missing.isEmpty
                ? []
                : await Task.detached { (try? core.catalogSongs(items: missing)) ?? [] }.value
            var next = streamed.makeIterator()
            let songs: [SongInfo?] = tracks.map { track in
                if let song = track.ownedSong { return song }
                return next.next() ?? nil
            }
            let playable = songs.compactMap { $0 }
            let chosen: SongInfo? = songs.indices.contains(index) ? songs[index] : nil
            if playable.isEmpty || (!shuffled && chosen == nil) {
                unavailable()
            } else if shuffled {
                shuffle(playable)
            } else {
                play(playable, startingAt: songs.prefix(index).filter { $0 != nil }.count)
            }
        }
    }

    func page<T>(_ key: String, _ load: (VleerCore) -> T) -> T {
        if let hit = pages[key] as? T {
            return hit
        }
        let value = load(core)
        store(key, value)
        return value
    }

    func refreshPage<T: Sendable>(_ key: String, _ load: @escaping @Sendable (VleerCore) -> T) async -> T {
        let core = core
        let value = await Task.detached { load(core) }.value
        store(key, value)
        return value
    }

    private func store(_ key: String, _ value: Any) {
        if pages.count > 48 {
            pages.removeAll()
        }
        pages[key] = value
    }

    var cachedRanks: [String: Int]? {
        rankCache.flatMap { $0.version == libraryVersion ? $0.ranks : nil }
    }

    var cachedDates: [String: String]? {
        dateCache.flatMap { $0.version == libraryVersion ? $0.dates : nil }
    }

    func warm() {
        listWarmer?.cancel()
        listWarmer = Task {
            let ranks = await addedRanks()
            let dates = await songDates()
            if !lists.isEmpty {
                try? await Task.sleep(for: .seconds(1))
            }
            if Task.isCancelled { return }
            await warmList("albums", ranks: ranks) { try $0.albums(query: "", offset: 0, limit: 20000) }
            await warmList("artists", ranks: ranks) { try $0.artists(query: "", offset: 0, limit: 20000) }
            await warmList("genres", ranks: ranks) { try $0.genres(query: "") }
            await warmList("playlists", ranks: ranks) { try $0.playlists(query: "", offset: 0, limit: 20000) }
            await warmList("songs", ranks: ranks, dates: dates) {
                try $0.songs(query: nil, order: .default, ascending: true, offset: 0, limit: 20000)
            }
        }
    }

    private func warmList<T: Sortable>(
        _ key: String,
        ranks: [String: Int],
        dates: [String: String] = [:],
        _ load: @escaping @Sendable (VleerCore) throws -> [T]
    ) async {
        let core = core
        let order = SortOrder.stored(key)
        let list = await Task.detached(priority: .utility) { () -> ListSnapshot<T> in
            let items = (try? load(core)) ?? []
            return ListSnapshot(items: items, order: order, shown: order.sortedNow(items, ranks: ranks, dates: dates))
        }.value
        lists[key] = list
    }

    func snapshot<T: Sortable>(_ key: String, order: SortOrder) -> ListSnapshot<T>? {
        guard var list = lists[key] as? ListSnapshot<T>, let ranks = cachedRanks else { return nil }
        if list.order != order {
            list.order = order
            list.shown = order.sortedNow(list.items, ranks: ranks, dates: cachedDates ?? [:])
            lists[key] = list
        }
        return list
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

@MainActor
enum AutoTest {
    static func runIfRequested(engine: Engine) {
        let environment = ProcessInfo.processInfo.environment
        guard let count = environment["VLEER_AUTOTEST"].flatMap(Int.init), count > 0 else { return }
        let core = engine.core
        let player = engine.player
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(3))
            let pool = await Task.detached { () -> [SongInfo] in
                let songs = (try? core.songs(query: nil, order: .default, ascending: true, offset: 0, limit: 600)) ?? []
                let format = environment["VLEER_AUTOTEST_FORMAT"]
                return songs.filter { song in
                    guard let source = try? core.playbackSource(songId: song.id), source.isRemote else { return false }
                    if let title = environment["VLEER_AUTOTEST_TITLE"], !song.title.contains(title) {
                        return false
                    }
                    return format == nil || (try? core.openStream(songId: song.id))?.info().format?.lowercased() == format
                }
            }.value
            let flags = environment.filter { $0.key.hasPrefix("VLEER_") }.map { "\($0.key)=\($0.value)" }.sorted()
            Diagnostics.write("autotest begin pool=\(pool.count) flags=\(flags)")
            if environment["VLEER_CONTROLS"] != nil {
                let picks = Array(pool.shuffled().prefix(2))
                guard picks.count == 2 else { return }
                func wait(_ seconds: Double) async {
                    try? await Task.sleep(for: .milliseconds(Int(seconds * 1000)))
                }
                func until(_ limit: Double, _ check: () -> Bool) async -> Double? {
                    let started = Date()
                    while Date().timeIntervalSince(started) < limit {
                        if check() {
                            return Date().timeIntervalSince(started)
                        }
                        await wait(0.05)
                    }
                    return nil
                }
                func format(_ value: Double?) -> String {
                    value.map { String(format: "%.2f", $0) } ?? "TIMEOUT"
                }
                player.start(core.queueSet(songIds: picks.map(\.id), startIndex: 0))
                let started = await until(15) { player.audioTime > 0.2 }
                await wait(1)
                player.seek(to: 60)
                let seekMiddle = await until(15) { player.audioTime > 60.2 }
                await wait(0.5)
                player.pause()
                let paused = player.audioTime
                await wait(1)
                let drift = player.audioTime - paused
                player.play()
                let resumed = await until(5) { player.audioTime > paused + 0.2 }
                player.seek(to: player.duration - 3)
                let seekEnd = await until(15) { player.audioTime > player.duration - 2.8 }
                let advanced = await until(15) { player.current?.id == picks[1].id && player.audioTime > 0.2 }
                Diagnostics.write("controls start=\(format(started)) seekMiddle=\(format(seekMiddle)) drift=\(format(drift)) resume=\(format(resumed)) seekEnd=\(format(seekEnd)) advance=\(format(advanced))")
                player.start(nil)
                Diagnostics.write("autotest done controls")
                return
            }
            var passed: [Double] = []
            var failed = 0
            for song in pool.shuffled().prefix(count) {
                player.start(nil)
                try? await Task.sleep(for: .milliseconds(500))
                let started = Date()
                player.start(core.queueSet(songIds: [song.id], startIndex: 0))
                var elapsed: Double?
                while Date().timeIntervalSince(started) < 25 {
                    try? await Task.sleep(for: .milliseconds(100))
                    if player.current?.id == song.id, player.audioTime > 0.3 {
                        elapsed = Date().timeIntervalSince(started)
                        break
                    }
                }
                if let elapsed {
                    passed.append(elapsed)
                } else {
                    failed += 1
                }
                Diagnostics.write("autotest result seconds=\(elapsed.map { String(format: "%.2f", $0) } ?? "TIMEOUT") failure=\(player.failure ?? "-") title=\(song.title)")
            }
            player.start(nil)
            let average = passed.isEmpty ? 0 : passed.reduce(0, +) / Double(passed.count)
            Diagnostics.write(String(format: "autotest done passed=%d failed=%d average=%.2f max=%.2f", passed.count, failed, average, passed.max() ?? 0))
        }
    }
}
