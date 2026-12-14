import SwiftUI
import VleerKit

extension EdgeInsets {
    static let row = EdgeInsets(top: 4, leading: Theme.margin, bottom: 4, trailing: Theme.margin)
}

extension View {
    func rootBar(_ title: String) -> some View {
        self
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .opacity(0)
                        .accessibilityHidden(true)
                }
                .sharedBackgroundVisibility(.hidden)
            }
    }

    func rootTitle(_ title: String) -> some View {
        self
            .rootBar(title)
            .ignoresSafeArea(.container, edges: .top)
            .contentMargins(.top, TitleMetrics.safeTop, for: .scrollContent)
            .scrollEdgeEffectHidden(true, for: .top)
    }

    func listRow() -> some View {
        self
            .listRowBackground(Theme.background)
            .listRowSeparator(.hidden)
            .listRowInsets(.row)
    }

    func barRow(bottom: CGFloat = Theme.gapSmall) -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: bottom, trailing: Theme.margin))
    }

    func titleRow() -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: Theme.gapSmall, trailing: Theme.margin))
    }

    func linkRow() -> some View {
        self
            .navigationLinkIndicatorVisibility(.hidden)
            .listRow()
    }
}
