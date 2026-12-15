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

    static let barItem: CGFloat = 44
    static let barTrailing: CGFloat = 16
    static let searchSlot: CGFloat = 64
}

private struct PageTitleModifier: ViewModifier {
    let title: String
    @State private var state = TitleState()
    @State private var appeared = false

    func body(content: Content) -> some View {
        let shown = appeared && state.scrolledOut
        content
            .environment(state)
            .task {
                try? await Task.sleep(for: .milliseconds(400))
                appeared = true
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .font(Theme.body)
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                        .frame(maxWidth: 220)
                        .opacity(shown ? 1 : 0)
                        .offset(y: shown ? 0 : 12)
                        .animation(.timingCurve(0.22, 1, 0.36, 1, duration: 0.3), value: shown)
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

extension View {
    @ViewBuilder
    func fillsViewport(_ fill: Bool) -> some View {
        if fill {
            containerRelativeFrame(.vertical, alignment: .top)
        } else {
            self
        }
    }
}

struct RootBar<Content: View>: View {
    @Environment(Engine.self) private var engine
    let tab: AppTab
    @ViewBuilder let content: () -> Content

    var body: some View {
        let hidden = engine.barItemsShown.contains(tab)
        GlassEffectContainer(spacing: 0) {
            HStack(spacing: 12) {
                content()
            }
        }
        .padding(.trailing, TitleMetrics.barTrailing - Theme.margin)
        .opacity(hidden ? 0 : 1)
        .allowsHitTesting(!hidden)
    }
}

struct RootBarGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        HStack(spacing: 16) {
            content()
                .frame(width: 38, height: 36)
                .contentShape(Rectangle())
        }
        .padding(4)
        .glassEffect(.regular.interactive(), in: .capsule)
    }
}

extension RootTitle where Trailing == EmptyView {
    init(title: String) {
        self.init(title: title) { EmptyView() }
    }
}

struct RootTitle<Trailing: View>: View {
    @Environment(TitleState.self) private var titleState: TitleState?
    let title: String
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        let threshold = TitleMetrics.barBottom
        return HStack(spacing: Theme.gapSmall) {
            Text(title)
                .font(Theme.pageTitle)
                .foregroundStyle(Theme.text)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .onGeometryChange(for: Bool.self) { proxy in
                    proxy.frame(in: .global).maxY < threshold
                } action: { scrolledOut in
                    titleState?.scrolledOut = scrolledOut
                }
            trailing()
        }
    }

    var barRow: some View {
        frame(height: TitleMetrics.barItem)
    }

    var listRow: some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: Theme.gapSmall, trailing: Theme.margin))
    }
}
