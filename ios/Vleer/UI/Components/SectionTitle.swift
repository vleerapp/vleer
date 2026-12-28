import SwiftUI
import VleerKit

struct SectionTitle: View {
    let title: String
    var badges: SourceBadges?

    var body: some View {
        HStack(spacing: Theme.gapSmall) {
            Text(title)
                .font(Theme.sectionTitle)
                .foregroundStyle(Theme.text)
            if let badges {
                SourceBadgeRow(sources: badges)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
