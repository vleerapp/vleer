import SwiftUI
import VleerKit

struct SongCollectionView<Header: View, Sections: View>: View {
    @Environment(Engine.self) private var engine
    let songs: [SongInfo]
    var sortable = true
    var playlistId: String?
    var showsPlayBar = true
    var more: MenuTarget?
    var onRemoved: (() -> Void)?
    var keys: [SortKey] = [.dateAdded, .name, .artist, .album, .releaseDate]
    var sortStoreKey: String?
    var tracks: [AlbumTrack]?
    @ViewBuilder let header: () -> Header
    @ViewBuilder let sections: () -> Sections

    @State private var shown: [SongInfo] = []
    @State private var ranks: [String: Int] = [:]
    @State private var dates: [String: String] = [:]
    @State private var order: SortOrder

    init(
        songs: [SongInfo],
        sortable: Bool = true,
        playlistId: String? = nil,
        showsPlayBar: Bool = true,
        more: MenuTarget? = nil,
        onRemoved: (() -> Void)? = nil,
        keys: [SortKey] = [.dateAdded, .name, .artist, .album, .releaseDate],
        sortStoreKey: String? = nil,
        tracks: [AlbumTrack]? = nil,
        @ViewBuilder header: @escaping () -> Header,
        @ViewBuilder sections: @escaping () -> Sections
    ) {
        self.songs = songs
        self.sortable = sortable
        self.playlistId = playlistId
        self.showsPlayBar = showsPlayBar
        self.more = more
        self.onRemoved = onRemoved
        self.keys = keys
        self.sortStoreKey = sortStoreKey
        self.tracks = tracks
        self.header = header
        self.sections = sections
        let fallback = keys.first.map { SortOrder(key: $0, ascending: $0.startsAscending) } ?? SortOrder()
        _order = State(initialValue: sortStoreKey.map { SortOrder.stored($0, fallback: fallback) } ?? fallback)
    }

    private var displayed: [SongInfo] {
        guard sortable else { return songs }
        if shown.isEmpty && !songs.isEmpty {
            return order.sortedNow(
                songs,
                ranks: ranks.isEmpty ? (engine.cachedRanks ?? [:]) : ranks,
                dates: dates.isEmpty ? (engine.cachedDates ?? [:]) : dates
            )
        }
        return shown
    }

    var body: some View {
        List {
            VStack(spacing: 16) {
                header()
                if showsPlayBar {
                    PlayShuffleBar(
                        onPlay: {
                            if let tracks {
                                engine.playTracks(tracks)
                            } else {
                                engine.play(displayed, startingAt: 0)
                            }
                        },
                        onShuffle: {
                            if let tracks {
                                engine.playTracks(tracks, shuffled: true)
                            } else {
                                engine.shuffle(displayed)
                            }
                        },
                        downloadSongIds: songs.map(\.id)
                    )
                    .disabled(songs.isEmpty && (tracks?.isEmpty ?? true))
                }
            }
            .barRow(bottom: showsPlayBar ? Theme.gap : Theme.gapSmall)

            sections()

            if !showsPlayBar {
                SectionTitle(title: "Songs")
                    .barRow(bottom: Theme.gap)
            }

            if let tracks {
                TrackRows(tracks: tracks)
            } else {
                ForEach(Array(displayed.enumerated()), id: \.offset) { index, song in
                    SongRow(song: song, queue: displayed, index: index, playlistId: playlistId, topSeparator: true)
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .screenBackground()
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if sortable {
                    SortMenuButton(order: $order, keys: keys, storeKey: sortStoreKey)
                }
                if let more {
                    MoreMenuButton(target: more, onRemoved: onRemoved)
                }
            }
        }
        .sortedTask(songs, order: order, ranks: ranks, dates: dates, into: $shown)
        .task(id: engine.libraryVersion) {
            if sortable {
                ranks = await engine.addedRanks()
                dates = await engine.songDates()
            }
        }
    }
}

extension SongCollectionView where Sections == EmptyView {
    init(
        songs: [SongInfo],
        sortable: Bool = true,
        playlistId: String? = nil,
        showsPlayBar: Bool = true,
        more: MenuTarget? = nil,
        onRemoved: (() -> Void)? = nil,
        keys: [SortKey] = [.dateAdded, .name, .artist, .album, .releaseDate],
        sortStoreKey: String? = nil,
        tracks: [AlbumTrack]? = nil,
        @ViewBuilder header: @escaping () -> Header
    ) {
        self.init(
            songs: songs,
            sortable: sortable,
            playlistId: playlistId,
            showsPlayBar: showsPlayBar,
            more: more,
            onRemoved: onRemoved,
            keys: keys,
            sortStoreKey: sortStoreKey,
            tracks: tracks,
            header: header,
            sections: { EmptyView() }
        )
    }
}
