import SwiftUI
import VleerKit

struct PlaylistsView: View {
    @Environment(Engine.self) private var engine
    @State private var playlists: [PlaylistInfo] = []
    @State private var shown: [PlaylistInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var order = SortOrder.stored("playlists")
    @State private var query = ""
    @State private var loaded = false

    private var visible: [PlaylistInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter { $0.name.localizedCaseInsensitiveContains(text) }
    }

    var body: some View {
        NavigationStack(path: engine.pathBinding(.playlists)) {
            SearchableScroll(
                query: $query,
                prompt: "Search playlists",
                letters: order.letters(visible),
                descending: !order.ascending,
                placeholder: loaded && playlists.isEmpty
                    ? AnyView(EmptyState(icon: "playlist", title: "No playlists yet", message: "Create one with the plus button."))
                    : nil
            ) {
                RootTitle(title: "Playlists") {
                    RootBar(tab: .playlists) {
                        RootBarGroup {
                            SortMenuButton(order: $order, keys: [.dateAdded, .name], storeKey: "playlists")
                            createButton
                        }
                        AccountButton()
                    }
                }
                .barRow
                    .padding(.horizontal, Theme.margin)
                    .padding(.bottom, Theme.gapSmall)
            } content: {
                ForEach(Array(order.groups(visible).enumerated()), id: \.offset) { section, group in
                    if let letter = group.letter {
                        LetterHeader(letter: letter, top: section == 0 ? Theme.gapSmall : Theme.margin + 4)
                    }
                    LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                        ForEach(group.items, id: \.index) { entry in
                            NavigationLink(value: entry.item) {
                                MediaCard(imageId: entry.item.imageId, title: entry.item.name, subtitle: "\(entry.item.songCount) songs", badges: engine.badges(.playlist, entry.item.id))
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
            .tabRoot("Playlists", tab: .playlists, rest: TitleMetrics.searchSlot)
            .toolbar {
                ToolbarItemGroup(placement: .topBarTrailing) {
                    SortMenuButton(order: $order, keys: [.dateAdded, .name], storeKey: "playlists")
                    createButton
                }
                ToolbarSpacer(.fixed, placement: .topBarTrailing)
                ToolbarItem(placement: .topBarTrailing) {
                    AppMenu()
                }
            }
            .routes()
            .sortedTask(playlists, order: order, ranks: ranks, into: $shown)
        }
        .onAppear {
            guard playlists.isEmpty, let list: ListSnapshot<PlaylistInfo> = engine.snapshot("playlists", order: order) else { return }
            playlists = list.items
            shown = list.shown
            ranks = engine.cachedRanks ?? [:]
            loaded = !playlists.isEmpty
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            playlists = (try? await Task.detached { try core.playlists(query: "", offset: 0, limit: 20000) }.value) ?? []
            loaded = true
            ranks = await engine.addedRanks()
        }
    }

    private var createButton: some View {
        Button {
            engine.playlistPrompt = .create(adding: nil)
        } label: {
            DIcon(name: "plus", color: Theme.text)
        }
        .accessibilityLabel("Create Playlist")
    }
}
