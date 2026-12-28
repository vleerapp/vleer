import SwiftUI
import VleerKit

private enum SearchFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case songs = "Songs"
    case artists = "Artists"
    case albums = "Albums"
    case playlists = "Playlists"

    var id: Self { self }
}

struct SearchView: View {
    @Environment(Engine.self) private var engine
    @State private var query = ""
    @State private var filter = SearchFilter.all
    @State private var found: Found?
    @State private var page: SearchPage?
    @FocusState private var searchFocused: Bool

    var body: some View {
        let searching = searchFocused || !query.isEmpty
        NavigationStack(path: engine.pathBinding(.search)) {
            Group {
                if term != nil, [.artists, .albums, .playlists].contains(filter) {
                    grid
                        .id(filter)
                } else {
                    List {
                        if term == nil {
                            EmptyState(icon: "search", title: "Search your library", message: nil)
                                .frame(height: 420)
                                .listRowBackground(Color.clear)
                                .listRowSeparator(.hidden)
                        } else {
                            results
                        }
                    }
                    .id(filter)
                    .contentMargins(.top, 0, for: .scrollContent)
                    .listStyle(.plain)
                    .scrollContentBackground(.hidden)
                    .scrollDismissesKeyboard(.immediately)
                    .environment(\.defaultMinListRowHeight, 0)
                }
            }
            .safeAreaBar(edge: .top, spacing: 0) {
                header(searching: searching)
            }
            .scrollEdgeEffectStyle(.hard, for: .top)
            .scrollEdgeEffectHidden(false, for: .top)
            .ignoresSafeArea(.container, edges: .top)
            .animation(Theme.searchSpring, value: searching)
            .screenBackground()
            .tabRoot("Search", tab: .search, follows: false)
            .appMenu(hidden: searching)
            .onChange(of: searching) { _, now in
                if !now {
                    filter = .all
                }
            }
            .onChange(of: engine.searchFocusRequest) { _, _ in
                searchFocused = true
            }
            .routes()
        }
        .task(id: CatalogQuery(text: query.trimmingCharacters(in: .whitespaces), source: engine.catalogSource?.id)) {
            found = nil
            guard let term, engine.catalogSource != nil else { return }
            try? await Task.sleep(for: .milliseconds(300))
            guard !Task.isCancelled else { return }
            do {
                let items = try await engine.catalogResults(term)
                if !Task.isCancelled {
                    found = Found(term: term, items: items, failed: false)
                }
            } catch {
                if !Task.isCancelled {
                    found = Found(term: term, items: [], failed: true)
                }
            }
        }
        .task(id: PageKey(term: term, source: engine.catalogSource?.id, found: answer, library: engine.libraryVersion)) {
            guard let term else {
                page = nil
                return
            }
            if engine.catalogSource == nil {
                try? await Task.sleep(for: .milliseconds(200))
                guard !Task.isCancelled else { return }
            }
            let core = engine.core
            let items = answer?.items ?? []
            let next = try? await Task.detached { try core.searchPage(query: term, found: items) }.value
            if !Task.isCancelled {
                page = next
            }
        }
    }

    private func header(searching: Bool) -> some View {
        VStack(spacing: 0) {
            if !searching {
                RootTitle(title: "Search") {
                    RootBar(tab: .search) { AccountButton() }
                }
                .barRow
                .padding(.horizontal, Theme.margin)
                .padding(.bottom, Theme.gap)
                .transition(.move(edge: .top).combined(with: .opacity))
            }
            LibrarySearchField(
                text: $query,
                prompt: "Songs, albums, artists",
                reveal: 1,
                focus: $searchFocused,
                onSubmit: { searchFocused = false }
            )
            .padding(.horizontal, Theme.margin)
            .padding(.bottom, searching ? Theme.gapSmall : Theme.gap)
            if searching {
                filters
                    .padding(.bottom, Theme.gap)
                    .transition(.asymmetric(
                        insertion: .opacity.animation(.easeOut(duration: 0.2).delay(0.18)),
                        removal: .opacity.animation(.easeOut(duration: 0.1))
                    ))
            }
        }
        .padding(.top, TitleMetrics.safeTop)
    }

    private var filters: some View {
        ScrollView(.horizontal) {
            GlassEffectContainer(spacing: Theme.gapSmall) {
                HStack(spacing: Theme.gapSmall) {
                    ForEach(SearchFilter.allCases) { option in
                        DesktopButton(
                            title: option.rawValue,
                            variant: option == filter ? .accent : .standard,
                            height: Theme.buttonLabel
                        ) {
                            filter = option
                        }
                        .accessibilityAddTraits(option == filter ? .isSelected : [])
                    }
                }
            }
        }
        .contentMargins(.horizontal, Theme.margin, for: .scrollContent)
        .contentMargins(.vertical, 0, for: .scrollContent)
        .scrollIndicators(.hidden)
        .scrollClipDisabled()
    }

    private var term: String? {
        let text = query.trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    private var answer: Found? {
        found?.term == term ? found : nil
    }

    private var note: String? {
        if engine.catalogSource != nil {
            guard let answer else { return "Searching Apple Music..." }
            if answer.failed { return "Could not search Apple Music" }
        }
        guard let page else { return nil }
        let count = switch filter {
        case .all: page.top.count
        case .songs: page.songs.count
        case .artists: page.artists.count
        case .albums: page.albums.count
        case .playlists: page.playlists.count
        }
        return count == 0 ? "No Results Found" : nil
    }

    @ViewBuilder
    private var noteText: some View {
        if let note {
            Text(note)
                .font(Theme.subtext)
                .foregroundStyle(Theme.textSecondary)
        }
    }

    @ViewBuilder
    private var results: some View {
        if let page {
            if filter == .songs {
                TrackRows(tracks: page.songs)
            } else {
                ForEach(Array(page.top.enumerated()), id: \.offset) { position, pick in
                    top(page, pick, place: (row: position, rows: page.top.count))
                }
            }
        }
        if note != nil {
            noteText
                .listRow()
        }
    }

    @ViewBuilder
    private func top(_ page: SearchPage, _ pick: SearchPick, place: (row: Int, rows: Int)) -> some View {
        let at = Int(pick.index)
        switch pick.kind {
        case .song:
            TrackRowAt(tracks: page.songs, index: at, place: place)
        case .artist:
            SearchRow(entry: page.artists[at], index: place.row, count: place.rows)
        case .album:
            SearchRow(entry: page.albums[at], index: place.row, count: place.rows)
        case .playlist:
            SearchRow(entry: page.playlists[at], index: place.row, count: place.rows)
        }
    }

    private var cards: [SearchEntry] {
        switch filter {
        case .artists: page?.artists ?? []
        case .albums: page?.albums ?? []
        case .playlists: page?.playlists ?? []
        case .all, .songs: []
        }
    }

    private var grid: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                LazyVGrid(columns: Theme.gridColumns, spacing: Theme.gap) {
                    ForEach(Array(cards.enumerated()), id: \.offset) { _, entry in
                        SearchCard(entry: entry)
                    }
                }
                noteText
            }
            .padding(.horizontal, Theme.margin)
        }
        .contentMargins(.top, 0, for: .scrollContent)
        .scrollDismissesKeyboard(.immediately)
    }
}

private struct SearchRow: View {
    @Environment(Engine.self) private var engine
    let entry: SearchEntry
    let index: Int
    let count: Int

    var body: some View {
        switch entry {
        case .artist(let artist):
            row(
                imageId: artist.imageId,
                title: artist.name,
                subtitle: "Artist",
                badges: engine.badges(.artist, artist.id),
                circular: true,
                target: .artist(artist)
            ) { engine.push(artist) }
        case .album(let album):
            row(
                imageId: album.imageId,
                title: album.title,
                subtitle: labelled("Album", album.artist),
                badges: engine.badges(.album, album.id),
                target: .album(album)
            ) { engine.push(album) }
        case .playlist(let playlist):
            row(
                imageId: playlist.imageId,
                title: playlist.name,
                subtitle: labelled("Playlist", "\(playlist.songCount) songs"),
                badges: engine.badges(.playlist, playlist.id),
                target: .playlist(playlist)
            ) { engine.push(playlist) }
        case .catalog(let item):
            row(
                imageId: item.artwork,
                title: item.title,
                subtitle: item.kind == .artist ? "Artist" : labelled(item.kind == .album ? "Album" : "Playlist", item.credit),
                badges: engine.catalogBadges,
                circular: item.kind == .artist,
                target: nil
            ) { engine.push(item) }
        }
    }

    private func labelled(_ kind: String, _ detail: String?) -> String {
        guard let detail, !detail.isEmpty else { return kind }
        return "\(kind) · \(detail)"
    }

    private func row(
        imageId: String?,
        title: String,
        subtitle: String,
        badges: SourceBadges,
        circular: Bool = false,
        target: MenuTarget?,
        open: @escaping () -> Void
    ) -> some View {
        Button(action: open) {
            NavigationRow(
                imageId: imageId,
                showsArt: true,
                title: title,
                subtitle: subtitle,
                circular: circular,
                badges: badges
            )
        }
        .buttonStyle(.plain)
        .padding(.vertical, 4)
        .overlay(alignment: .top) {
            if index == 0 {
                separator
            }
        }
        .overlay(alignment: .bottom) {
            if index < count - 1 {
                separator
            }
        }
        .menu(target)
        .listRowBackground(Theme.background)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets(top: 0, leading: Theme.margin, bottom: 0, trailing: Theme.margin))
    }

    private var separator: some View {
        Rectangle()
            .fill(Theme.elementHover)
            .frame(height: 1)
            .padding(.leading, Theme.rowArt + Theme.gap)
    }
}

private struct SearchCard: View {
    @Environment(Engine.self) private var engine
    let entry: SearchEntry

    var body: some View {
        switch entry {
        case .catalog(let item):
            Button {
                engine.push(item)
            } label: {
                MediaCard(
                    imageId: item.artwork,
                    title: item.title,
                    subtitle: item.kind == .artist ? nil : item.credit,
                    circular: item.kind == .artist,
                    badges: engine.catalogBadges
                )
            }
            .buttonStyle(.plain)
        case .artist(let artist):
            Button {
                engine.push(artist)
            } label: {
                MediaCard(imageId: artist.imageId, title: artist.name, circular: true, badges: engine.badges(.artist, artist.id))
            }
            .buttonStyle(.plain)
            .menu(.artist(artist))
        case .album(let album):
            Button {
                engine.push(album)
            } label: {
                MediaCard(imageId: album.imageId, title: album.title, subtitle: album.artist, badges: engine.badges(.album, album.id))
            }
            .buttonStyle(.plain)
            .menu(.album(album))
        case .playlist(let playlist):
            Button {
                engine.push(playlist)
            } label: {
                MediaCard(imageId: playlist.imageId, title: playlist.name, subtitle: "\(playlist.songCount) songs", badges: engine.badges(.playlist, playlist.id))
            }
            .buttonStyle(.plain)
            .menu(.playlist(playlist))
        }
    }
}

private struct CatalogQuery: Equatable {
    let text: String
    let source: String?
}

private struct Found: Equatable {
    let term: String
    let items: [CatalogItem]
    let failed: Bool
}

private struct PageKey: Equatable {
    let term: String?
    let source: String?
    let found: Found?
    let library: Int
}
