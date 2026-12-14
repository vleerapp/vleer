import VleerKit

extension SongInfo: @retroactive Identifiable {}

extension AlbumInfo: @retroactive Identifiable {}

extension ArtistInfo: @retroactive Identifiable {}

extension PlaylistInfo: @retroactive Identifiable {}

extension GenreInfo: @retroactive Identifiable {}

extension ServerInfo: @retroactive Identifiable {}

extension SearchHit: @retroactive Identifiable {}
extension MissingFile: @retroactive Identifiable {
    public var id: String { path }
}
extension ScanFolder: @retroactive Identifiable {
    public var id: String { path }
}
