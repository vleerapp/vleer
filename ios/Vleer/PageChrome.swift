import SwiftUI

@MainActor
@Observable
final class TitleState {
    var scrolledOut = false
}

enum TitleMetrics {
    @MainActor
    static var safeTop: CGFloat {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first?.keyWindow?.safeAreaInsets.top ?? 59
    }

    @MainActor
    static var barBottom: CGFloat {
        safeTop + 44
    }
}

private struct PageTitleModifier: ViewModifier {
    let title: String
    @State private var state = TitleState()

    func body(content: Content) -> some View {
        content
            .environment(state)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .font(Theme.itemTitle)
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                        .frame(maxWidth: 220)
                        .opacity(state.scrolledOut ? 1 : 0)
                        .offset(y: state.scrolledOut ? 0 : 12)
                        .animation(.timingCurve(0.22, 1, 0.36, 1, duration: 0.3), value: state.scrolledOut)
                }
                .sharedBackgroundVisibility(.hidden)
            }
    }
}

extension View {
    func pageTitle(_ title: String) -> some View {
        modifier(PageTitleModifier(title: title))
    }
}

struct RootTitle: View {
    @Environment(TitleState.self) private var titleState: TitleState?
    let title: String

    var body: some View {
        let threshold = TitleMetrics.barBottom
        return Text(title)
            .font(Theme.largeTitle)
            .foregroundStyle(Theme.text)
            .lineLimit(1)
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: Bool.self) { proxy in
                proxy.frame(in: .global).maxY < threshold
            } action: { scrolledOut in
                titleState?.scrolledOut = scrolledOut
            }
    }

    var listRow: some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: Theme.gapSmall, trailing: Theme.margin))
    }
}

struct LibrarySearchField: View {
    @Binding var text: String
    var prompt: String
    var reveal: CGFloat
    @FocusState private var focused: Bool

    var body: some View {
        let fraction = max(0, min(1, reveal))
        let grow = fraction
        HStack(spacing: Theme.gapSmall) {
            DIcon(name: "search", color: Theme.textSecondary)
            TextField("", text: $text, prompt: Text(prompt).foregroundStyle(Theme.textSecondary))
                .font(Theme.body)
                .foregroundStyle(Theme.text)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.search)
                .focused($focused)
            if !text.isEmpty {
                Button {
                    text = ""
                } label: {
                    DIcon(name: "x", color: Theme.textSecondary)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, Theme.gap)
        .frame(height: 48)
        .opacity(max(0, min(1, (fraction - 0.6) / 0.4)))
        .frame(height: max(2, 48 * grow))
        .clipped()
        .glassEffect(.regular, in: .capsule)
        .opacity(min(1, fraction * 10))
        .allowsHitTesting(fraction > 0.95)
    }
}

struct SearchSnap: ScrollTargetBehavior {
    let height: CGFloat
    let inset: CGFloat

    func updateTarget(_ target: inout ScrollTarget, context: TargetContext) {
        let normalized = target.rect.minY + inset
        if normalized > 0 && normalized < height {
            target.rect.origin.y = (normalized < height / 2 ? 0 : height) - inset
        }
    }
}

struct SearchableScroll<Header: View, Content: View>: View {
    @Binding var query: String
    let prompt: String
    var letters: [LetterEntry] = []
    var descending = false
    @ViewBuilder let header: () -> Header
    @ViewBuilder let content: () -> Content

    @State private var position = ScrollPosition()
    @State private var offset: CGFloat = 64
    @State private var insetTop: CGFloat = 0
    @State private var headerHeight: CGFloat = 0
    @State private var containerHeight: CGFloat = 0
    @State private var contentHeight: CGFloat = 0
    @State private var didStart = false
    private let slot: CGFloat = 64

    private func start() {
        guard !didStart, headerHeight > 0, containerHeight > 0, contentHeight >= containerHeight + slot - 1 else { return }
        didStart = true
        DispatchQueue.main.async {
            position.scrollTo(y: slot)
        }
    }

    var body: some View {
        GeometryReader { outer in
            scroll(safeInsets: outer.safeAreaInsets)
        }
    }

    private func scroll(safeInsets: EdgeInsets) -> some View {
        let s = max(0, min(slot, offset))
        let reveal = 1 - s / slot
        return ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 0) {
                    LibrarySearchField(text: $query, prompt: prompt, reveal: reveal)
                        .padding(.horizontal, Theme.margin)
                        .frame(height: slot)
                        .offset(y: headerHeight + s / 2 + min(0, offset - 0) * 0)
                        .zIndex(1)
                    header()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { headerHeight = $0 }
                        .offset(y: max(-slot, min(0, offset - slot)))
                    content()
                }
                .frame(minHeight: containerHeight + slot + headerHeight, alignment: .top)
            }
            .scrollPosition($position)
            .scrollIndicators(letters.isEmpty || !query.isEmpty ? .automatic : .hidden)
            .scrollEdgeEffectHidden(offset <= slot + 1, for: .top)
            .scrollTargetBehavior(SearchSnap(height: slot, inset: 0))
            .overlay(alignment: .trailing) {
                if !letters.isEmpty && query.isEmpty {
                    LetterSidebar(entries: letters, descending: descending) { entry in
                        proxy.scrollTo("letter-\(entry.letter)", anchor: .top)
                    }
                    .padding(.top, safeInsets.top)
                    .padding(.bottom, safeInsets.bottom)
                }
            }
            .onScrollGeometryChange(for: CGFloat.self) { geometry in
                geometry.contentOffset.y + geometry.contentInsets.top
            } action: { _, value in
                offset = value
            }
            .onScrollGeometryChange(for: CGSize.self) { geometry in
                CGSize(width: geometry.contentSize.height, height: geometry.containerSize.height)
            } action: { _, value in
                contentHeight = value.width
                containerHeight = value.height
                start()
            }
            .onScrollGeometryChange(for: CGFloat.self) { geometry in
                geometry.contentInsets.top
            } action: { _, value in
                insetTop = value
                start()
            }
            .onChange(of: headerHeight) { _, _ in
                start()
            }
        }
    }
}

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
                    .font(Theme.mini)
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

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.gapSmall) {
            Text(letter)
                .font(Theme.heading)
                .foregroundStyle(Theme.text)
            Rectangle()
                .fill(Theme.elementHover)
                .frame(height: 1)
        }
        .padding(.horizontal, Theme.margin)
        .padding(.top, Theme.margin + 4)
        .padding(.bottom, Theme.gapSmall)
        .id("letter-\(letter)")
    }
}
