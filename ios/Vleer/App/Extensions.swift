import VleerKit

extension SongInfo: @retroactive Identifiable {}

extension AlbumInfo: @retroactive Identifiable {}

extension ArtistInfo: @retroactive Identifiable {}

extension PlaylistInfo: @retroactive Identifiable {}

extension GenreInfo: @retroactive Identifiable {}

extension ServerInfo: @retroactive Identifiable {}

extension SearchHit: @retroactive Identifiable {}

extension CatalogItem {
    
    var isStation: Bool { kind == .playlist && id.hasPrefix("ra.") }

    var stub: SongInfo {
        SongInfo(id: id, title: title, artist: credit, albumId: nil, album: nil, durationMs: Int32(clamping: durationMs), imageId: artwork)
    }
}
extension ArtistRelease: @retroactive Identifiable {
    public var id: String { key }
}

extension AlbumTrack {
    var ownedSong: SongInfo? {
        if case .owned(let song, _) = self { return song }
        return nil
    }

    var missingItem: CatalogItem? {
        if case .missing(let item) = self { return item }
        return nil
    }

    var durationMs: Int {
        switch self {
        case .owned(let song, _): Int(song.durationMs)
        case .missing(let item): Int(item.durationMs)
        }
    }
}

extension MissingFile: @retroactive Identifiable {
    public var id: String { path }
}
extension ScanFolder: @retroactive Identifiable {
    public var id: String { path }
}
