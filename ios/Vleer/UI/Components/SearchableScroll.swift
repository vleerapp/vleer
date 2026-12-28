import SwiftUI

struct LibrarySearchField: View {
    @Binding var text: String
    var prompt: String
    var reveal: CGFloat
    var focus: FocusState<Bool>.Binding?
    var onSubmit: () -> Void = {}
    @FocusState private var focused: Bool

    var body: some View {
        let fraction = max(0, min(1, reveal))
        let height = max(2, 48 * fraction)
        let focusBinding = focus ?? $focused
        let closeShown = focusBinding.wrappedValue || !text.isEmpty
        GlassEffectContainer(spacing: Theme.gapSmall) {
            HStack(spacing: closeShown ? Theme.gapSmall : -48) {
                HStack(spacing: Theme.gapSmall) {
                    DIcon(name: "search", color: Theme.textSecondary)
                    TextField("", text: $text, prompt: Text(prompt).foregroundStyle(Theme.textSecondary))
                        .font(Theme.body)
                        .foregroundStyle(Theme.text)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.search)
                        .onSubmit(onSubmit)
                        .focused(focusBinding)
                }
                .padding(.horizontal, Theme.gap)
                .frame(height: 48)
                .opacity(max(0, min(1, (fraction - 0.6) / 0.4)))
                .frame(height: height)
                .clipped()
                .glassEffect(.regular, in: .capsule)
                Button {
                    text = ""
                    focusBinding.wrappedValue = false
                } label: {
                    DIcon(name: "x", color: Theme.text)
                        .opacity(closeShown ? 1 : 0)
                        .frame(width: 48, height: closeShown ? height : max(0, height - 8))
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .glassEffect(.regular.interactive(), in: .circle)
                .allowsHitTesting(closeShown)
                .accessibilityHidden(!closeShown)
                .accessibilityLabel("Close Search")
            }
        }
        .animation(Theme.searchSpring, value: closeShown)
        .geometryGroup()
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
    var placeholder: AnyView?
    @ViewBuilder let header: () -> Header
    @ViewBuilder let content: () -> Content

    @State private var position = ScrollPosition()
    @State private var offset = TitleMetrics.searchSlot
    @State private var insetTop: CGFloat = 0
    @State private var headerHeight: CGFloat = 0
    @State private var containerHeight: CGFloat = 0
    @State private var contentHeight: CGFloat = 0
    @State private var didStart = false
    private let slot = TitleMetrics.searchSlot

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
                if let placeholder {
                    VStack(spacing: 0) {
                        header()
                        placeholder
                            .frame(maxHeight: .infinity)
                    }
                    .fillsViewport(true)
                } else {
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
            }
            .scrollPosition($position)
            .scrollIndicators(placeholder != nil || (!letters.isEmpty && query.isEmpty) ? .hidden : .automatic)
            .modifier(EdgeFade(rest: slot))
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
