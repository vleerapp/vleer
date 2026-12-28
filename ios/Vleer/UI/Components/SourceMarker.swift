import SwiftUI
import VleerKit

struct SongDownloadStatus: View {
    @Environment(Engine.self) private var engine
    let songId: String

    var body: some View {
        if engine.pendingDownloads.contains(songId) {
            ProgressRing(progress: engine.currentDownload == songId ? engine.downloadRatio : 0, size: 16)
                .accessibilityLabel("Downloading")
        }
    }
}

extension Engine {
    func badges(_ kind: ItemKind, _ id: String, apple: Bool = false) -> SourceBadges {
        _ = (libraryVersion, downloadsVersion, serversVersion)
        return core.sourceBadges(kind: kind, id: id, apple: apple)
    }

    var catalogBadges: SourceBadges {
        _ = (libraryVersion, serversVersion)
        return core.catalogBadges()
    }

    func sharedApple(_ items: [SourceBadges]) -> SourceBadges? {
        let apple = catalogBadges
        let only = !apple.badges.isEmpty && !items.isEmpty && items.allSatisfy { $0.badges == apple.badges }
        return only ? apple : nil
    }
}

extension SourceBadge {
    var tint: Color {
        if icon == "warning" { return Theme.warning }
        return color.map { Color(hex: $0) } ?? Theme.textSecondary
    }
}

struct SourceBadgeView: View {
    let badge: SourceBadge
    var large = false

    var body: some View {
        HStack(spacing: 4) {
            DIcon(name: badge.icon, color: badge.tint, size: large ? 16 : 12)
            Text(badge.name)
                .font(Theme.badge)
                .foregroundStyle(badge.tint)
                .lineLimit(1)
        }
        .padding(.horizontal, large ? 6 : 4)
        .padding(.vertical, large ? 2 : 0)
        .background(badge.tint.opacity(0.14))
        .frame(height: 20)
    }
}

struct SourceBadgeRow: View {
    let sources: SourceBadges
    var large = false

    var body: some View {
        if !sources.badges.isEmpty {
            ShrinkRow {
                ForEach(Array(sources.badges.enumerated()), id: \.offset) { _, badge in
                    SourceBadgeView(badge: badge, large: large)
                }
            }
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(sources.label)
        }
    }
}

struct BadgedLine: View {
    let text: String
    let sources: SourceBadges

    var body: some View {
        if sources.badges.isEmpty {
            line
        } else {
            BadgedLayout(spacing: text.isEmpty ? 0 : 6) {
                line
                SourceBadgeRow(sources: sources)
            }
        }
    }

    private var line: some View {
        Text(text)
            .font(Theme.subtext)
            .foregroundStyle(Theme.textSecondary)
            .lineLimit(1)
    }
}

private struct ShrinkRow: Layout {
    private let spacing: CGFloat = 4
    private let widest: CGFloat = 148

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let sizes = fitted(proposal.width, subviews)
        return CGSize(
            width: sizes.reduce(0) { $0 + $1.width } + gaps(subviews),
            height: sizes.map(\.height).max() ?? 0
        )
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        for (subview, size) in zip(subviews, fitted(bounds.width, subviews)) {
            subview.place(at: CGPoint(x: x, y: bounds.midY), anchor: .leading, proposal: ProposedViewSize(size))
            x += size.width + spacing
        }
    }

    private func gaps(_ subviews: Subviews) -> CGFloat {
        spacing * CGFloat(max(subviews.count - 1, 0))
    }

    private func fitted(_ available: CGFloat?, _ subviews: Subviews) -> [CGSize] {
        var widths = subviews.map { min($0.sizeThatFits(.unspecified).width, widest) }
        if let available, widths.reduce(0, +) + gaps(subviews) > available + 0.5 {
            var remaining = max(available - gaps(subviews), 0)
            var cap = widest
            for (index, width) in widths.sorted().enumerated() {
                let even = remaining / CGFloat(widths.count - index)
                if width > even {
                    cap = even
                    break
                }
                remaining -= width
            }
            widths = widths.map { min($0, cap) }
        }
        return zip(subviews, widths).map { subview, width in
            CGSize(width: width, height: subview.sizeThatFits(ProposedViewSize(width: width, height: nil)).height)
        }
    }
}

private struct BadgedLayout: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let (text, badges) = measure(proposal.width, subviews)
        let textSize = subviews[0].sizeThatFits(text)
        let badgeSize = subviews[1].sizeThatFits(badges)
        return CGSize(
            width: textSize.width + spacing + badgeSize.width,
            height: max(textSize.height, badgeSize.height)
        )
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (text, badges) = measure(proposal.width ?? bounds.width, subviews)
        let textWidth = subviews[0].sizeThatFits(text).width
        subviews[0].place(at: CGPoint(x: bounds.minX, y: bounds.midY), anchor: .leading, proposal: text)
        subviews[1].place(at: CGPoint(x: bounds.minX + textWidth + spacing, y: bounds.midY), anchor: .leading, proposal: badges)
    }

    private func measure(_ width: CGFloat?, _ subviews: Subviews) -> (ProposedViewSize, ProposedViewSize) {
        guard let width else { return (.unspecified, .unspecified) }
        let reserved = min(subviews[0].sizeThatFits(.unspecified).width, width * 0.3)
        let badges = ProposedViewSize(width: max(width - reserved - spacing, 0), height: nil)
        let taken = subviews[1].sizeThatFits(badges).width
        return (ProposedViewSize(width: max(width - taken - spacing, 0), height: nil), badges)
    }
}

struct ProgressRing: View {
    let progress: Double
    let size: CGFloat

    var body: some View {
        ZStack {
            Circle()
                .stroke(Theme.border, lineWidth: 2)
            Circle()
                .trim(from: 0, to: min(max(progress, 0.04), 1))
                .stroke(Theme.accent, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .animation(.smooth(duration: 0.25), value: progress)
        }
        .frame(width: size, height: size)
    }
}
