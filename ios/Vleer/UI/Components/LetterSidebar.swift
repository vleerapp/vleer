import SwiftUI
import VleerKit

struct LetterSidebar: View {
    let entries: [LetterEntry]
    let descending: Bool
    let onSelect: (LetterEntry) -> Void

    @State private var lastLetter: String?
    private let cell: CGFloat = 16

    private var alphabet: [String] {
        let letters = (65...90).compactMap { UnicodeScalar($0).map { String($0) } }
        return (descending ? letters.reversed() : letters) + ["#"]
    }

    private func target(for letter: String) -> LetterEntry? {
        let order = alphabet
        guard let start = order.firstIndex(of: letter) else { return nil }
        for candidate in order[start...] {
            if let entry = entries.first(where: { $0.letter == candidate }) {
                return entry
            }
        }
        return entries.last
    }

    var body: some View {
        let present = Set(entries.map(\.letter))
        VStack(spacing: 0) {
            ForEach(alphabet, id: \.self) { letter in
                Text(letter)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.accent.opacity(present.contains(letter) ? 1 : 0.35))
                    .frame(width: Theme.margin, height: cell)
            }
        }
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { value in
                    let index = max(0, min(alphabet.count - 1, Int(value.location.y / cell)))
                    let letter = alphabet[index]
                    guard letter != lastLetter, let entry = target(for: letter) else { return }
                    lastLetter = letter
                    UISelectionFeedbackGenerator().selectionChanged()
                    onSelect(entry)
                }
                .onEnded { _ in lastLetter = nil }
        )
    }
}

struct LetterHeader: View {
    let letter: String
    var top: CGFloat = Theme.margin + 4

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.gapSmall) {
            Text(letter)
                .font(Theme.sectionTitle)
                .foregroundStyle(Theme.text)
            Rectangle()
                .fill(Theme.elementHover)
                .frame(height: 1)
        }
        .padding(.horizontal, Theme.margin)
        .padding(.top, top)
        .padding(.bottom, Theme.gapSmall)
        .id("letter-\(letter)")
    }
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
