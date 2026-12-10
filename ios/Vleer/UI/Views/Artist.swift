import SwiftUI
import VleerKit

struct ArtistDetailView: View {
    @Environment(Engine.self) private var engine
    let artist: ArtistInfo
    @State private var songs: [SongInfo] = []
    @State private var albums: [AlbumInfo] = []

    private var stats: String {
        let songNoun = songs.count == 1 ? "song" : "songs"
        let albumNoun = albums.count == 1 ? "album" : "albums"
        return "\(songs.count) \(songNoun) · \(albums.count) \(albumNoun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, showsPlayBar: false, more: .artist(artist), sortStoreKey: "artistSongs") {
            VStack(spacing: Theme.section) {
                DetailHeader(imageId: artist.imageId, title: artist.name, subtitle: stats, circular: true)
                if !albums.isEmpty {
                    VStack(alignment: .leading, spacing: Theme.gap) {
                        SectionTitle(title: "Albums")
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(alignment: .top, spacing: Theme.gap) {
                                ForEach(albums) { album in
                                    NavigationLink(value: album) {
                                        MediaCard(imageId: album.imageId, title: album.title, subtitle: album.year, width: 130)
                                    }
                                    .buttonStyle(.plain)
                                    .menu(.album(album))
                                }
                            }
                            .scrollTargetLayout()
                        }
                        .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
                        .scrollTargetBehavior(.viewAligned(limitBehavior: .never))
                        .padding(.horizontal, -Theme.margin)
                    }
                }
            }
            .padding(.bottom, Theme.gap)
        }
        .task {
            let core = engine.core
            let id = artist.id
            songs = (try? await Task.detached { try core.artistSongs(artistId: id) }.value) ?? []
            albums = (try? await Task.detached { try core.artistAlbums(artistId: id, appearsOn: false) }.value) ?? []
        }
    }
}
