import SwiftUI

struct BalancedLayout: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let subview = subviews.first else { return .zero }
        guard let available = proposal.width, available.isFinite else {
            return subview.sizeThatFits(.unspecified)
        }
        let full = subview.sizeThatFits(ProposedViewSize(width: available, height: nil))
        guard full.height > 0 else { return full }
        var low: CGFloat = 0
        var high = full.width
        for _ in 0..<9 {
            let middle = (low + high) / 2
            let height = subview.sizeThatFits(ProposedViewSize(width: middle, height: nil)).height
            if height > full.height + 0.5 {
                low = middle
            } else {
                high = middle
            }
        }
        let width = min(available, ceil(high) + 1)
        return CGSize(width: width, height: subview.sizeThatFits(ProposedViewSize(width: width, height: nil)).height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(
            at: bounds.origin,
            anchor: .topLeading,
            proposal: ProposedViewSize(width: bounds.width, height: bounds.height)
        )
    }
}

extension View {
    func balanced() -> some View {
        BalancedLayout { self }
    }
}
