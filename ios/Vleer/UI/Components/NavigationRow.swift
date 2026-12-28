import SwiftUI
import VleerKit

struct NavigationRow: View {
    var icon: String?
    var imageId: String?
    var showsArt = false
    let title: String
    var subtitle: String?
    var circular = false
    var showsArrow = true
    var badges: SourceBadges?

    var body: some View {
        HStack(spacing: Theme.gap) {
            if showsArt {
                CoverView(imageId: imageId, size: Theme.rowArt, circular: circular)
            } else if let icon {
                DIcon(name: icon, color: Theme.text)
            }
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                if let badges {
                    BadgedLine(text: subtitle ?? "", sources: badges)
                } else if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: Theme.gapSmall)
            if showsArrow {
                DIcon(name: "arrow-right", color: Theme.textMuted)
            }
        }
        .frame(minHeight: showsArt ? Theme.rowArt : 44)
        .contentShape(Rectangle())
    }

    private var hasSubtitle: Bool {
        !(subtitle ?? "").isEmpty
    }
}
