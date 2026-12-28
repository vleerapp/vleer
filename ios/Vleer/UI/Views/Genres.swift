import SwiftUI
import VleerKit

struct GenresView: View {
    @Environment(Engine.self) private var engine
    @State private var genres: [GenreInfo] = []
    @State private var loaded = false
    @State private var shown: [GenreInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("genres")
    @State private var query = ""

    private var visible: [GenreInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search genres",
            letters: order.letters(visible),
            descending: !order.ascending,
            placeholder: loaded && genres.isEmpty
                ? AnyView(EmptyState(icon: "genres", title: "No genres yet", message: "Add a music folder or a server in Settings."))
                : nil
        ) {
            RootTitle(title: "Genres")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            LibraryPlayShuffleBar(
                onPlay: { engine.playLibrary(shuffled: false, order: .genre) },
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
                            MediaCard(imageId: entry.item.imageId, title: entry.item.name, subtitle: "\(entry.item.songCount) songs")
                        }
                        .buttonStyle(.plain)
                        .menu(.genre(entry.item))
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, group.letter == nil ? 0 : Theme.gapSmall)
            }
        }
        .screenBackground()
        .pageTitle("Genres")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "genres")
        .sortedTask(genres, order: order, ranks: ranks, into: $shown)
        .onAppear {
            guard genres.isEmpty, let list: ListSnapshot<GenreInfo> = engine.snapshot("genres", order: order) else { return }
            genres = list.items
            shown = list.shown
            ranks = engine.cachedRanks ?? [:]
            loaded = !genres.isEmpty
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            genres = (try? await Task.detached { try core.genres(query: "") }.value) ?? []
            loaded = true
            ranks = await engine.addedRanks()
        }
    }
}
