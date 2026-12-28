import SwiftUI
import VleerKit

struct MenuLabel: View {
    let title: String
    let icon: String
    var destructive = false

    init(_ title: String, _ icon: String, destructive: Bool = false) {
        self.title = title
        self.icon = icon
        self.destructive = destructive
    }

    var body: some View {
        Label {
            Text(title)
        } icon: {
            Image(uiImage: Self.image(icon, color: destructive ? Theme.destructive : Theme.text))
        }
    }

    static func image(_ name: String, color: Color) -> UIImage {
        guard let base = UIImage(named: name) else { return UIImage() }
        return base.withTintColor(UIColor(color), renderingMode: .alwaysOriginal)
    }
}

enum MenuTarget {
    case song(SongInfo, queueIndex: Int? = nil, playlistId: String? = nil)
    case album(AlbumInfo)
    case artist(ArtistInfo)
    case playlist(PlaylistInfo)
    case genre(GenreInfo)
    case missing(CatalogItem)
}

extension CatalogItem {
    var suggestKey: String { "catalog:\(id)" }
}

extension SongInfo {
    static func stub(id: String) -> SongInfo {
        SongInfo(id: id, title: "", artist: "", albumId: nil, album: nil, durationMs: 0, imageId: nil)
    }
}

extension Engine {
    func load(_ target: MenuTarget, _ action: @escaping @MainActor ([SongInfo]) -> Void) {
        let core = core
        Task {
            let songs: [SongInfo] = await Task.detached {
                switch target {
                case .song(let song, _, _): return [song]
                case .album(let album): return (try? core.albumSongs(albumId: album.id)) ?? []
                case .artist(let artist): return (try? core.artistSongs(artistId: artist.id)) ?? []
                case .playlist(let playlist): return (try? core.playlistSongs(playlistId: playlist.id)) ?? []
                case .genre(let genre): return (try? core.genreSongs(genreId: genre.id)) ?? []
                case .missing(let item):
                    guard let songId = try? core.saveCatalogSong(catalogId: item.id) else { return [] }
                    return [SongInfo.stub(id: songId)]
                }
            }.value
            if !songs.isEmpty {
                action(songs)
                if case .missing = target, let source = (try? core.catalogSource()) ?? nil {
                    core.syncServer(serverId: source.id)
                }
            }
        }
    }
}

struct MenuData {
    var download: String?
    var removeDownload: String?
    var favorite = false
    var pinned = false
    var suggestion: Suggestion?
    var artists: [String] = []
    var playlists: [PlaylistInfo] = []
    var servers: [PlaylistServer] = []
}

struct MenuCache {
    var stamp: [Int] = []
    var items: [String: MenuData] = [:]
    var playlists: [PlaylistInfo]?
}

extension Engine {
    func menuItems(
        _ target: MenuTarget,
        onRemoved: (() -> Void)? = nil,
        isOwnPage: Bool = false,
        afterNavigate: (() -> Void)? = nil
    ) -> some View {
        MenuItems(
            engine: self,
            target: target,
            data: menuData(target),
            onRemoved: onRemoved,
            isOwnPage: isOwnPage,
            afterNavigate: afterNavigate
        ).items
    }

    private func menuData(_ target: MenuTarget) -> MenuData {
        let stamp = [libraryVersion, downloadsVersion, serversVersion, suggestVersion]
        if menuCache.stamp != stamp {
            menuCache = MenuCache(stamp: stamp)
        }
        let kind: ItemKind
        let id: String
        switch target {
        case .song(let song, _, _): (kind, id) = (ItemKind.song, song.id)
        case .album(let album): (kind, id) = (ItemKind.album, album.id)
        case .artist(let artist): (kind, id) = (ItemKind.artist, artist.id)
        case .playlist(let playlist): (kind, id) = (ItemKind.playlist, playlist.id)
        case .genre: return MenuData()
        case .missing(let item):
            return MenuData(suggestion: core.suggestion(songId: item.suggestKey), playlists: menuPlaylists())
        }
        let key = "\(kind):\(id)"
        if let hit = menuCache.items[key] {
            return hit
        }
        var data = MenuData()
        let state = core.itemState(kind: kind, id: id)
        data.favorite = state.favorite
        data.pinned = state.pinned
        if kind != .artist {
            let download = core.downloadMenu(kind: kind, id: id)
            data.download = download.download
            data.removeDownload = download.remove
        }
        if kind == .song || kind == .album {
            data.playlists = menuPlaylists()
        }
        if kind == .song {
            data.suggestion = core.suggestion(songId: id)
        }
        if kind == .album {
            data.artists = (try? core.albumDetails(albumId: id))?.artists ?? []
        }
        if kind == .playlist {
            data.servers = (try? core.playlistServers(playlistId: id)) ?? []
        }
        menuCache.items[key] = data
        return data
    }

    private func menuPlaylists() -> [PlaylistInfo] {
        let playlists = menuCache.playlists ?? (try? core.playlists(query: "", offset: 0, limit: 1000)) ?? []
        menuCache.playlists = playlists
        return playlists
    }
}

@MainActor
struct MenuItems {
    let engine: Engine
    let target: MenuTarget
    let data: MenuData
    var onRemoved: (() -> Void)?
    var isOwnPage = false
    var afterNavigate: (() -> Void)?

    @ViewBuilder
    var items: some View {
        switch target {
        case .song(let song, let queueIndex, let playlistId):
            songItems(song, queueIndex: queueIndex, playlistId: playlistId)
        case .album(let album):
            albumItems(album)
        case .artist(let artist):
            artistItems(artist)
        case .playlist(let playlist):
            playlistItems(playlist)
        case .genre:
            genreItems
        case .missing(let item):
            missingItems(item)
        }
    }

    @ViewBuilder
    private func queueItems(next: Bool = true) -> some View {
        Button {
            engine.load(target) { engine.playNext($0) }
        } label: {
            MenuLabel("Play Next", "play-next")
        }
        Button {
            engine.load(target) { engine.addToQueue($0) }
        } label: {
            MenuLabel("Add to Queue", "play-last")
        }
    }

    @ViewBuilder
    private func playlistMenu() -> some View {
        Menu {
            ForEach(data.playlists) { playlist in
                Button(playlist.name) {
                    engine.load(target) { songs in
                        try? engine.core.addToPlaylist(playlistId: playlist.id, songIds: songs.map(\.id))
                    }
                }
            }
            Button {
                engine.playlistPrompt = .create(adding: target)
            } label: {
                MenuLabel("Create Playlist", "plus")
            }
        } label: {
            MenuLabel("Add to Playlist", "playlist")
        }
    }

    @ViewBuilder
    private func suggestItems(_ songId: String) -> some View {
        if let suggestion = data.suggestion, suggestion.available {
            Divider()
            suggestItem(songId, .more, "Suggest More", "arrow-up", active: suggestion.current == .more)
            suggestItem(songId, .less, "Suggest Less", "arrow-down", active: suggestion.current == .less)
        }
    }

    private func suggestItem(
        _ songId: String,
        _ choice: Suggest,
        _ title: String,
        _ icon: String,
        active: Bool
    ) -> some View {
        Button {
            engine.suggest(songId, active ? nil : choice)
        } label: {
            MenuLabel(active ? "Undo \(title)" : title, icon)
        }
    }

    @ViewBuilder
    private func artistLinks(_ names: [String]) -> some View {
        ForEach(names, id: \.self) { name in
            Button {
                engine.openArtist(name, then: afterNavigate)
            } label: {
                MenuLabel(names.count == 1 ? "Go to Artist" : "Go to \(name)", "artist")
            }
        }
    }

    @ViewBuilder
    private func downloadItem(_ kind: ItemKind, _ id: String) -> some View {
        if let title = data.download {
            Button {
                engine.download(kind, id)
            } label: {
                MenuLabel(title, "download")
            }
        }
    }

    @ViewBuilder
    private func removeDownloadItem(_ kind: ItemKind, _ id: String) -> some View {
        if let title = data.removeDownload {
            Button(role: .destructive) {
                engine.removeDownload(kind, id)
            } label: {
                MenuLabel(title, "download-off", destructive: true)
            }
        }
    }

    @ViewBuilder
    private func favoritePin(_ kind: ItemKind, _ id: String, favorite: Bool = true) -> some View {
        if favorite {
            Button {
                try? engine.core.setItemFavorite(kind: kind, id: id, favorite: !data.favorite)
            } label: {
                MenuLabel(data.favorite ? "Unfavorite" : "Favorite", data.favorite ? "unfavorite" : "favorite")
            }
        }
        Button {
            try? engine.core.setItemPinned(kind: kind, id: id, pinned: !data.pinned)
        } label: {
            MenuLabel(data.pinned ? "Unpin" : "Pin", data.pinned ? "unpin" : "pin")
        }
    }

    @ViewBuilder
    private func songItems(_ song: SongInfo, queueIndex: Int?, playlistId: String?) -> some View {
        downloadItem(.song, song.id)
        queueItems()
        Divider()
        playlistMenu()
        Divider()
        favoritePin(.song, song.id)
        suggestItems(song.id)
        if queueIndex == nil {
            Divider()
            artistLinks(song.artist.components(separatedBy: ", ").filter { !$0.isEmpty })
            if let albumId = song.albumId {
                Button {
                    if let album = try? engine.core.albumInfo(albumId: albumId) {
                        engine.push(album)
                        afterNavigate?()
                    }
                } label: {
                    MenuLabel("Go to Album", "album")
                }
            }
        }
        if let playlistId {
            Divider()
            Button {
                try? engine.core.removeFromPlaylist(playlistId: playlistId, songId: song.id)
            } label: {
                MenuLabel("Remove from Playlist", "x")
            }
        }
        removeDownloadItem(.song, song.id)
        if let queueIndex {
            Divider()
            Button(role: .destructive) {
                engine.core.removeFromQueue(index: UInt32(queueIndex))
            } label: {
                MenuLabel("Remove from Queue", "x", destructive: true)
            }
        } else {
            Divider()
            Button(role: .destructive) {
                try? engine.core.removeFromLibrary(kind: .song, id: song.id)
            } label: {
                MenuLabel("Delete from Library", "trash", destructive: true)
            }
        }
    }

    @ViewBuilder
    private func albumItems(_ album: AlbumInfo) -> some View {
        downloadItem(.album, album.id)
        queueItems()
        Divider()
        playlistMenu()
        Divider()
        favoritePin(.album, album.id)
        Divider()
        artistLinks(data.artists)
        Divider()
        removeDownloadItem(.album, album.id)
        Button(role: .destructive) {
            try? engine.core.removeFromLibrary(kind: .album, id: album.id)
            onRemoved?()
        } label: {
            MenuLabel("Delete from Library", "trash", destructive: true)
        }
    }

    @ViewBuilder
    private func artistItems(_ artist: ArtistInfo) -> some View {
        Button {
            engine.load(target) { engine.play($0, startingAt: 0) }
        } label: {
            MenuLabel("Play All Songs", "play")
        }
        Divider()
        favoritePin(.artist, artist.id)
        if !isOwnPage {
            Divider()
            Button {
                engine.push(artist)
            } label: {
                MenuLabel("Go to Albums", "album")
            }
        }
    }

    @ViewBuilder
    private func playlistItems(_ playlist: PlaylistInfo) -> some View {
        downloadItem(.playlist, playlist.id)
        queueItems()
        Divider()
        favoritePin(.playlist, playlist.id, favorite: false)
        Button {
            engine.playlistPrompt = .rename(playlist)
        } label: {
            MenuLabel("Rename Playlist", "properties")
        }
        Button {
            engine.coverPlaylist = playlist.id
            engine.pickingCover = true
        } label: {
            MenuLabel("Change Cover", "album")
        }
        serverItems(playlist.id)
        Divider()
        Button {
            try? engine.core.clearPlaylist(playlistId: playlist.id)
        } label: {
            MenuLabel("Clear Playlist", "eraser")
        }
        Divider()
        removeDownloadItem(.playlist, playlist.id)
        Button(role: .destructive) {
            try? engine.core.deletePlaylist(playlistId: playlist.id)
            onRemoved?()
        } label: {
            MenuLabel("Delete Playlist", "trash", destructive: true)
        }
    }

    @ViewBuilder
    private func serverItems(_ playlistId: String) -> some View {
        if !data.servers.isEmpty {
            Divider()
            ForEach(data.servers, id: \.id) { server in
                if server.linked {
                    Button {
                        try? engine.core.unlinkPlaylist(playlistId: playlistId, serverId: server.id)
                    } label: {
                        MenuLabel("Unlink from \(server.name)", "unlink")
                    }
                } else {
                    Button {
                        engine.core.uploadPlaylist(playlistId: playlistId, serverId: server.id)
                    } label: {
                        MenuLabel("Upload to \(server.name)", "upload")
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func missingItems(_ item: CatalogItem) -> some View {
        Button {
            engine.load(target) { _ in }
        } label: {
            MenuLabel("Add to Library", "plus")
        }
        Divider()
        playlistMenu()
        Divider()
        Button {
            engine.load(target) { songs in
                for song in songs {
                    try? engine.core.setItemFavorite(kind: .song, id: song.id, favorite: true)
                }
            }
        } label: {
            MenuLabel("Favorite", "favorite")
        }
        Button {
            engine.load(target) { songs in
                for song in songs {
                    try? engine.core.setItemPinned(kind: .song, id: song.id, pinned: true)
                }
            }
        } label: {
            MenuLabel("Pin", "pin")
        }
        suggestItems(item.suggestKey)
        Divider()
        artistLinks(item.artists.isEmpty ? [item.artist].filter { !$0.isEmpty } : item.artists.map(\.name))
        if item.album?.isEmpty == false {
            Button {
                engine.openAlbum(of: item, then: afterNavigate)
            } label: {
                MenuLabel("Go to Album", "album")
            }
        }
    }

    @ViewBuilder
    private var genreItems: some View {
        Button {
            engine.load(target) { engine.play($0, startingAt: 0) }
        } label: {
            MenuLabel("Play", "play")
        }
        Button {
            engine.load(target) { engine.shuffle($0) }
        } label: {
            MenuLabel("Shuffle", "shuffle")
        }
        Divider()
        queueItems()
    }
}

private struct ItemMenu: ViewModifier {
    @Environment(Engine.self) private var engine
    let target: MenuTarget?

    func body(content: Content) -> some View {
        content.contextMenu {
            if let target {
                engine.menuItems(target)
            }
        }
    }
}

extension View {
    func menu(_ target: MenuTarget?) -> some View {
        modifier(ItemMenu(target: target))
    }

    func moreMenu(_ target: MenuTarget, onRemoved: (() -> Void)? = nil) -> some View {
        toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                MoreMenuButton(target: target, onRemoved: onRemoved)
            }
        }
    }
}

struct MoreMenuButton: View {
    @Environment(Engine.self) private var engine
    let target: MenuTarget
    var onRemoved: (() -> Void)?

    var body: some View {
        Menu {
            engine.menuItems(target, onRemoved: onRemoved, isOwnPage: true)
        } label: {
            DIcon(name: "dots", color: Theme.textSecondary)
        }
    }
}
