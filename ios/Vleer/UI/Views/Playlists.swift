import SwiftUI
import VleerKit

struct PlaylistsView: View {
    @Environment(Engine.self) private var engine
    @State private var playlists: [PlaylistInfo] = []
    @State private var shown: [PlaylistInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("playlists")
    @State private var query = ""

    private var visible: [PlaylistInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search playlists",
            letters: order.letters(visible),
            descending: !order.ascending
        ) {
            RootTitle(title: "Playlists")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { section, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter, top: section == 0 ? Theme.gapSmall : Theme.margin + 4)
                }
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(group.items, id: \.index) { entry in
                        NavigationLink(value: entry.item) {
                            MediaCard(imageId: entry.item.imageId, title: entry.item.name, subtitle: "\(entry.item.songCount) songs")
                        }
                        .buttonStyle(.plain)
                        .menu(.playlist(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.gapSmall)
            }
        }
        .screenBackground()
        .pageTitle("Playlists")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "playlists")
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    engine.playlistPrompt = .create(adding: nil)
                } label: {
                    DIcon(name: "plus", color: Theme.text)
                }
                .accessibilityLabel("Create Playlist")
            }
        }
        .sortedTask(playlists, order: order, ranks: ranks, into: $shown)
        .task(id: engine.libraryVersion) {
            let core = engine.core
            playlists = (try? await Task.detached { try core.playlists(query: "", offset: 0, limit: 20000) }.value) ?? []
            ranks = await engine.addedRanks()
        }
    }
}
