import SwiftUI
import VleerKit

struct ArtistsView: View {
    @Environment(Engine.self) private var engine
    @State private var artists: [ArtistInfo] = []
    @State private var loaded = false
    @State private var shown: [ArtistInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("artists")
    @State private var query = ""

    private var visible: [ArtistInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        SearchableScroll(
            query: $query,
            prompt: "Search artists",
            letters: order.letters(visible),
            descending: !order.ascending,
            placeholder: loaded && artists.isEmpty
                ? AnyView(EmptyState(icon: "artist", title: "No artists yet", message: "Add a music folder or a server in Settings."))
                : nil
        ) {
            RootTitle(title: "Artists")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {
            LibraryPlayShuffleBar(
                onPlay: { engine.playLibrary(shuffled: false) },
                onShuffle: { engine.playLibrary(shuffled: true) }
            )
            .padding(.horizontal, Theme.margin)
            .padding(.top, Theme.gapSmall)
            .padding(.bottom, order.groups(visible).first?.letter == nil ? Theme.gap - Theme.rowPadding : Theme.gap)
            ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { section, group in
                if let letter = group.letter {
                    LetterHeader(letter: letter, top: section == 0 ? 0 : Theme.margin + Theme.rowPadding)
                }
                ForEach(group.items, id: \.index) { entry in
                    NavigationLink(value: entry.item) {
                        NavigationRow(imageId: entry.item.imageId, showsArt: true, title: entry.item.name, circular: true, badges: engine.badges(.artist, entry.item.id))
                            .padding(.horizontal, Theme.margin)
                            .padding(.vertical, Theme.rowPadding)
                    }
                    .buttonStyle(.plain)
                    .menu(.artist(entry.item))
                }
            }
        }
        .screenBackground()
        .pageTitle("Artists")
        .sortMenu($order, keys: [.dateAdded, .name], storeKey: "artists")
        .sortedTask(artists, order: order, ranks: ranks, into: $shown)
        .onAppear {
            guard artists.isEmpty, let list: ListSnapshot<ArtistInfo> = engine.snapshot("artists", order: order) else { return }
            artists = list.items
            shown = list.shown
            ranks = engine.cachedRanks ?? [:]
            loaded = !artists.isEmpty
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            artists = (try? await Task.detached { try core.artists(query: "", offset: 0, limit: 20000) }.value) ?? []
            loaded = true
            ranks = await engine.addedRanks()
        }
    }
}
