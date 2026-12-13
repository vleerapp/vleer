import SwiftUI
import VleerKit

struct EmptyState: View {
    let icon: String
    let title: String
    var message: String?

    var body: some View {
        VStack(spacing: Theme.gapSmall) {
            DIcon(name: icon, color: Theme.text, size: 32)
            Text(title).font(Theme.sectionTitle).foregroundStyle(Theme.text)
            if let message {
                Text(message)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(Theme.section)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
