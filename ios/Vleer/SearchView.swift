import SwiftUI
import VleerKit

struct SearchView: View {
    @Environment(Engine.self) private var engine
    @State private var query = ""
    @State private var hits: [SearchHit] = []
    @FocusState private var searchFocused: Bool

    var body: some View {
        NavigationStack(path: engine.pathBinding(.search)) {
            List {
                ForEach(hits) { hit in
                    row(for: hit)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .screenBackground()
            .navigationTitle("Search")
            .navigationBarTitleDisplayMode(.large)
            .searchable(text: $query, prompt: "Songs, albums, artists")
            .searchFocused($searchFocused)
            .onChange(of: engine.searchFocusRequest) { _, _ in
                searchFocused = true
            }
            .routes()
            .overlay {
                if hits.isEmpty {
                    EmptyState(
                        icon: "search",
                        title: query.isEmpty ? "Search your library" : "No results",
                        message: query.isEmpty ? nil : "Nothing matches \"\(query)\"."
                    )
                }
            }
        }
        .task(id: query) {
            let text = query.trimmingCharacters(in: .whitespaces)
            guard !text.isEmpty else {
                hits = []
                return
            }
            try? await Task.sleep(for: .milliseconds(200))
            guard !Task.isCancelled else { return }
            let core = engine.core
            hits = (try? await Task.detached { try core.search(query: text, limit: 50) }.value) ?? []
        }
    }

    @ViewBuilder
    private func row(for hit: SearchHit) -> some View {
        let label = NavigationRow(
            imageId: hit.imageId,
            showsArt: true,
            title: hit.name,
            subtitle: hit.kind,
            circular: hit.kind == "Artist"
        )
        switch hit.kind {
        case "Song":
            HStack(spacing: Theme.gap) {
                Button {
                    engine.player.start(engine.core.queueSet(songIds: [hit.id], startIndex: 0))
                } label: {
                    NavigationRow(
                        imageId: hit.imageId,
                        showsArt: true,
                        title: hit.name,
                        subtitle: hit.kind,
                        showsArrow: false
                    )
                }
                .buttonStyle(.plain)
                Menu {
                    MenuItems(target: .song(SongInfo.stub(id: hit.id)))
                } label: {
                    DIcon(name: "dots", color: Theme.textMuted)
                        .frame(width: Theme.icon + Theme.gapSmall, height: Theme.rowArt)
                        .contentShape(Rectangle())
                }
            }
            .listRow()
            .menu(.song(SongInfo.stub(id: hit.id)))
        case "Album":
            NavigationLink(value: AlbumInfo(id: hit.id, title: hit.name, artist: nil, imageId: hit.imageId, year: nil)) { label }
                .linkRow()
                .menu(.album(AlbumInfo(id: hit.id, title: hit.name, artist: nil, imageId: hit.imageId, year: nil)))
        case "Artist":
            NavigationLink(value: ArtistInfo(id: hit.id, name: hit.name, imageId: hit.imageId)) { label }
                .linkRow()
                .menu(.artist(ArtistInfo(id: hit.id, name: hit.name, imageId: hit.imageId)))
        default:
            NavigationLink(value: PlaylistInfo(id: hit.id, name: hit.name, imageId: hit.imageId, songCount: 0)) { label }
                .linkRow()
                .menu(.playlist(PlaylistInfo(id: hit.id, name: hit.name, imageId: hit.imageId, songCount: 0)))
        }
    }
}
