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
                        .font(Theme.itemTitle)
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
