import SwiftUI
import VleerKit

struct SongsView: View {
    @Environment(Engine.self) private var engine
    @State private var songs: [SongInfo] = []
    @State private var shown: [SongInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var dates: [String: String] = [:]
    @State private var order = SortOrder.stored("songs")
    @State private var query = ""

    private var visible: [SongInfo] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return shown }
        return shown.filter {
            $0.title.localizedCaseInsensitiveContains(text) || $0.artist.localizedCaseInsensitiveContains(text)
        }
    }

    var body: some View {
        let rows = visible
        SearchableScroll(
            query: $query,
            prompt: "Search songs",
            letters: order.letters(rows),
            descending: !order.ascending,
            placeholder: songs.isEmpty
                ? AnyView(EmptyState(icon: "songs", title: "No songs yet", message: "Add a server in Settings."))
                : nil
        ) {
            RootTitle(title: "Songs")
                .padding(.horizontal, Theme.margin)
                .padding(.vertical, Theme.gapSmall)
        } content: {

            if !songs.isEmpty {
                LibraryPlayShuffleBar(
                    onPlay: { engine.play(rows, startingAt: 0) },
                    onShuffle: { engine.shuffle(rows) }
                )
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.gapSmall)
                .padding(.bottom, order.groups(rows).first?.letter == nil ? Theme.gap - Theme.rowPadding : Theme.gap)
                .disabled(rows.isEmpty)

                ForEach(Array(order.groups(rows).enumerated()), id: \.offset) { section, group in
                    if let letter = group.letter {
                        LetterHeader(letter: letter, top: section == 0 ? 0 : Theme.margin + Theme.rowPadding)
                    }
                    ForEach(group.items, id: \.index) { entry in
                        SongRow(song: entry.item, queue: rows, index: entry.index, inList: false)
                    }
                }
            }
        }
        .screenBackground()
        .pageTitle("Songs")
        .sortMenu($order, keys: [.dateAdded, .name, .artist, .album, .releaseDate], storeKey: "songs")
        .sortedTask(songs, order: order, ranks: ranks, dates: dates, into: $shown)
        .onAppear {
            guard songs.isEmpty, let list: ListSnapshot<SongInfo> = engine.snapshot("songs", order: order) else { return }
            songs = list.items
            shown = list.shown
            ranks = engine.cachedRanks ?? [:]
            dates = engine.cachedDates ?? [:]
        }
        .task(id: engine.libraryVersion) {
            let core = engine.core
            songs = (try? await Task.detached {
                try core.songs(query: nil, order: .default, ascending: true, offset: 0, limit: 20000)
            }.value) ?? []
            ranks = await engine.addedRanks()
            dates = await engine.songDates()
        }
    }
}
