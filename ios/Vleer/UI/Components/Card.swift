import SwiftUI
import VleerKit

struct MediaCard: View {
    let imageId: String?
    let title: String
    var subtitle: String?
    var width: CGFloat?
    var circular = false

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            CoverView(imageId: imageId, size: width, circular: circular)
            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(Theme.itemTitle)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: width ?? .infinity, alignment: .leading)
        }
    }
}
