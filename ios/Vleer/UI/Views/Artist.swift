import SwiftUI
import VleerKit

struct ArtistDetailView: View {
    @Environment(Engine.self) private var engine
    let artist: ArtistInfo
    @State private var loaded: ArtistPage?

    private var page: ArtistPage {
        loaded ?? engine.page("artist:\(artist.id)", ArtistPage.load(artist.id))
    }

    private var songs: [SongInfo] { page.songs }
    private var albums: [AlbumInfo] { page.albums }

    private var stats: String {
        let songNoun = songs.count == 1 ? "song" : "songs"
        let albumNoun = albums.count == 1 ? "album" : "albums"
        return "\(songs.count) \(songNoun) · \(albums.count) \(albumNoun)"
    }

    var body: some View {
        SongCollectionView(songs: songs, showsPlayBar: false, more: .artist(artist), sortStoreKey: "artistSongs") {
            VStack(spacing: Theme.section) {
                DetailHeader(imageId: artist.imageId, title: artist.name, subtitle: stats, circular: true)
                DesktopButton(title: "Play", icon: "play", variant: .accent, height: Theme.controlLabel) {
                    engine.play(songs, startingAt: 0)
                }
                .frame(width: 160)
                .disabled(songs.isEmpty)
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
        .task(id: engine.libraryRefresh) {
            loaded = await engine.refreshPage("artist:\(artist.id)", ArtistPage.load(artist.id))
        }
    }
}

struct ArtistPage: Sendable {
    let songs: [SongInfo]
    let albums: [AlbumInfo]

    static func load(_ id: String) -> @Sendable (VleerCore) -> ArtistPage {
        { core in
            ArtistPage(
                songs: (try? core.artistSongs(artistId: id)) ?? [],
                albums: (try? core.artistAlbums(artistId: id, appearsOn: false)) ?? []
            )
        }
    }
}
