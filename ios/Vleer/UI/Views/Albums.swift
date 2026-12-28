import SwiftUI
import VleerKit

struct AlbumsView: View {
    @Environment(Engine.self) private var engine
    @State private var albums: [AlbumInfo] = []
    @State private var loaded = false
    @State private var shown: [AlbumInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("albums")
    @State private var query = ""

    private var visible: [AlbumInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter {
            $0.title.localizedCaseInsensitiveContains(text) || ($0.artist ?? "").localizedCaseInsensitiveContains(text)
        }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search albums",
            letters: order.letters(visible),
            descending: !order.ascending,
            placeholder: loaded && albums.isEmpty
                ? AnyView(EmptyState(icon: "album", title: "No albums yet", message: "Add a music folder or a server in Settings."))
                : nil
        ) {
            RootTitle(title: "Albums")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            LibraryPlayShuffleBar(
                onPlay: { engine.playLibrary(shuffled: false, order: .album) },
                onShuffle: { engine.playLibrary(shuffled: true) }
            )
            .padding(.horizontal, Theme.margin)
            .padding(.top, Theme.gapSmall)
            .padding(.bottom, Theme.gap)
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { section, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter, top: section == 0 ? 0 : Theme.margin + Theme.rowPadding)
                }
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(group.items, id: \.index) { entry in
                        NavigationLink(value: entry.item) {
                            MediaCard(imageId: entry.item.imageId, title: entry.item.title, subtitle: entry.item.artist, badges: engine.badges(.album, entry.item.id))
                        }
                        .buttonStyle(.plain)
                        .menu(.album(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
            }
        }
        .screenBackground()
        .pageTitle("Albums")
        .sortMenu($order, keys: [.dateAdded, .name, .artist, .releaseDate], storeKey: "albums")
        .sortedTask(albums, order: order, ranks: ranks, into: $shown)
        .onAppear {
            guard albums.isEmpty, let list: ListSnapshot<AlbumInfo> = engine.snapshot("albums", order: order) else { return }
            albums = list.items
            shown = list.shown
            ranks = engine.cachedRanks ?? [:]
            loaded = !albums.isEmpty
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            albums = (try? await Task.detached { try core.albums(query: "", offset: 0, limit: 20000) }.value) ?? []
            loaded = true
            ranks = await engine.addedRanks()
        }
    }
}
