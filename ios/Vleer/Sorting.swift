import SwiftUI
import VleerKit

enum SortKey: String, Hashable {
    case playlistOrder = "Playlist Order"
    case dateAdded = "Date Added"
    case name = "Name"
    case artist = "Artist"
    case album = "Album"
    case releaseDate = "Release Date"

    var startsAscending: Bool { self != .dateAdded && self != .releaseDate }
}

struct LetterEntry {
    let letter: String

    static func letter(for text: String) -> String {
        guard let first = text.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil)
            .uppercased().first, first.isASCII, first.isLetter
        else { return "#" }
        return String(first)
    }
}

struct LetterGroup<T> {
    let letter: String?
    let items: [(index: Int, item: T)]
}

protocol Sortable: Sendable {
    var sortID: String { get }
    var sortName: String { get }
    var sortArtist: String { get }
    var sortAlbum: String { get }
    var sortDate: String { get }
}

extension Sortable {
    var sortAlbum: String { "" }
    var sortDate: String { "" }
}

struct SortOrder: Hashable {
    var key = SortKey.dateAdded
    var ascending = false

    static func stored(_ name: String, fallback: SortOrder = SortOrder()) -> SortOrder {
        let defaults = UserDefaults.standard
        guard let raw = defaults.string(forKey: "sort.\(name).key"), let key = SortKey(rawValue: raw) else {
            return fallback
        }
        return SortOrder(key: key, ascending: defaults.bool(forKey: "sort.\(name).ascending"))
    }

    func store(_ name: String) {
        let defaults = UserDefaults.standard
        defaults.set(key.rawValue, forKey: "sort.\(name).key")
        defaults.set(ascending, forKey: "sort.\(name).ascending")
    }

    mutating func select(_ newKey: SortKey) {
        if newKey == key {
            ascending.toggle()
        } else {
            key = newKey
            ascending = newKey.startsAscending
        }
    }

    func detail(for key: SortKey, ascending: Bool) -> String {
        switch key {
        case .playlistOrder: ascending ? "As added" : "Reversed"
        case .dateAdded, .releaseDate: ascending ? "Oldest first" : "Newest first"
        case .name, .artist, .album: ascending ? "A-Z" : "Z-A"
        }
    }

    var isAlphabetical: Bool {
        key == .name || key == .artist || key == .album
    }

    private func letterText<T: Sortable>(_ item: T) -> String {
        switch key {
        case .artist: item.sortArtist
        case .album: item.sortAlbum
        default: item.sortName
        }
    }

    func letters<T: Sortable>(_ items: [T]) -> [LetterEntry] {
        guard isAlphabetical else { return [] }
        var seen = Set<String>()
        var entries: [LetterEntry] = []
        for item in items {
            let letter = LetterEntry.letter(for: letterText(item))
            if seen.insert(letter).inserted {
                entries.append(LetterEntry(letter: letter))
            }
        }
        return entries
    }

    func groups<T: Sortable>(_ items: [T]) -> [LetterGroup<T>] {
        guard isAlphabetical else {
            return [LetterGroup(letter: nil, items: items.enumerated().map { (index: $0.offset, item: $0.element) })]
        }
        var result: [LetterGroup<T>] = []
        var currentLetter: String?
        var current: [(index: Int, item: T)] = []
        for (index, item) in items.enumerated() {
            let letter = LetterEntry.letter(for: letterText(item))
            if letter != currentLetter {
                if let currentLetter {
                    result.append(LetterGroup(letter: currentLetter, items: current))
                }
                currentLetter = letter
                current = []
            }
            current.append((index: index, item: item))
        }
        if let currentLetter {
            result.append(LetterGroup(letter: currentLetter, items: current))
        }
        return result
    }

    func sorted<T: Sortable>(_ items: [T], ranks: [String: Int], dates: [String: String] = [:]) async -> [T] {
        let key = key
        let ascending = ascending
        var positions = [String: Int](minimumCapacity: items.count)
        if key == .playlistOrder {
            for (index, item) in items.enumerated() where positions[item.sortID] == nil {
                positions[item.sortID] = index
            }
        }
        let alphabetical = isAlphabetical
        return await Task.detached(priority: .userInitiated) {
            items.sorted { lhs, rhs in
                let result: ComparisonResult
                if alphabetical {
                    let leftText: String
                    let rightText: String
                    switch key {
                    case .artist:
                        leftText = lhs.sortArtist
                        rightText = rhs.sortArtist
                    case .album:
                        leftText = lhs.sortAlbum
                        rightText = rhs.sortAlbum
                    default:
                        leftText = lhs.sortName
                        rightText = rhs.sortName
                    }
                    let leftSymbol = LetterEntry.letter(for: leftText) == "#"
                    let rightSymbol = LetterEntry.letter(for: rightText) == "#"
                    if leftSymbol != rightSymbol {
                        return rightSymbol
                    }
                }
                switch key {
                case .playlistOrder:
                    let left = positions[lhs.sortID] ?? 0
                    let right = positions[rhs.sortID] ?? 0
                    result = left == right ? .orderedSame : (left < right ? .orderedAscending : .orderedDescending)
                case .album:
                    let byAlbum = lhs.sortAlbum.localizedCaseInsensitiveCompare(rhs.sortAlbum)
                    result = byAlbum == .orderedSame ? lhs.sortName.localizedCaseInsensitiveCompare(rhs.sortName) : byAlbum
                case .releaseDate:
                    let left = lhs.sortDate.isEmpty ? (dates[lhs.sortID] ?? "") : lhs.sortDate
                    let right = rhs.sortDate.isEmpty ? (dates[rhs.sortID] ?? "") : rhs.sortDate
                    result = left.compare(right)
                case .dateAdded:
                    let left = ranks[lhs.sortID] ?? Int.max
                    let right = ranks[rhs.sortID] ?? Int.max
                    result = left == right ? .orderedSame : (left > right ? .orderedAscending : .orderedDescending)
                case .name:
                    result = lhs.sortName.localizedCaseInsensitiveCompare(rhs.sortName)
                case .artist:
                    let byArtist = lhs.sortArtist.localizedCaseInsensitiveCompare(rhs.sortArtist)
                    result = byArtist == .orderedSame ? lhs.sortName.localizedCaseInsensitiveCompare(rhs.sortName) : byArtist
                }
                return ascending ? result == .orderedAscending : result == .orderedDescending
            }
        }.value
    }
}

struct SortMenuButton: View {
    @Binding var order: SortOrder
    let keys: [SortKey]
    var storeKey: String?

    var body: some View {
        Menu {
            ForEach(keys, id: \.self) { key in
                let active = order.key == key
                let ascending = active ? order.ascending : key.startsAscending
                Button {
                    order.select(key)
                    if let storeKey {
                        order.store(storeKey)
                    }
                } label: {
                    Text(key.rawValue)
                    if active {
                        Text(order.detail(for: key, ascending: order.ascending))
                    }
                    Image(uiImage: MenuLabel.image(active ? "check" : "blank", color: Theme.text))
                }
            }
        } label: {
            DIcon(name: "sort", color: Theme.text)
        }
    }
}

private struct SortToken: Hashable {
    let order: SortOrder
    let count: Int
    let first: String?
    let last: String?
    let rankCount: Int
    let dateCount: Int
}

extension View {
    func sortMenu(_ order: Binding<SortOrder>, keys: [SortKey], storeKey: String? = nil) -> some View {
        toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                SortMenuButton(order: order, keys: keys, storeKey: storeKey)
            }
        }
    }

    func sortedTask<T: Sortable>(
        _ items: [T],
        order: SortOrder,
        ranks: [String: Int],
        dates: [String: String] = [:],
        into shown: Binding<[T]>
    ) -> some View {
        task(
            id: SortToken(
                order: order,
                count: items.count,
                first: items.first?.sortID,
                last: items.last?.sortID,
                rankCount: ranks.count,
                dateCount: dates.count
            )
        ) {
            let result = await order.sorted(items, ranks: ranks, dates: dates)
            if !Task.isCancelled {
                shown.wrappedValue = result
            }
        }
    }
}

extension SongInfo: Sortable {
    var sortID: String { id }
    var sortName: String { title }
    var sortArtist: String { artist }
    var sortAlbum: String { album ?? "" }
}

extension AlbumInfo: Sortable {
    var sortID: String { id }
    var sortName: String { title }
    var sortArtist: String { artist ?? "" }
    var sortDate: String { year ?? "" }
}

extension ArtistInfo: Sortable {
    var sortID: String { id }
    var sortName: String { name }
    var sortArtist: String { name }
}

extension PlaylistInfo: Sortable {
    var sortID: String { id }
    var sortName: String { name }
    var sortArtist: String { "" }
}

extension GenreInfo: Sortable {
    var sortID: String { id }
    var sortName: String { name }
    var sortArtist: String { "" }
}
