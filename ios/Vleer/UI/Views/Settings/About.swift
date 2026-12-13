import SwiftUI
import VleerKit

struct AboutView: View {
    @Environment(\.openURL) private var openURL

    var body: some View {
        let about = aboutInfo()
        SettingsPage(title: "About") {
            Image("logo")
                .resizable()
                .scaledToFit()
                .frame(width: 96, height: 96)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Vleer")
                    .font(Theme.sectionTitle)
                    .foregroundStyle(Theme.text)
                Text(about.description)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                Text(about.license)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
            }

            SettingsSection(title: "About") {
                SettingsControlRow(title: "Version", detail: "Current version: \(about.version)") {}
                SettingsDivider()
                link("Source code", detail: "Vleer is free and open source on GitHub", label: "GitHub", url: about.repository)
                SettingsDivider()
                link("Website", detail: "News, downloads and documentation", label: "vleer.app", url: about.website)
            }
        }
    }

    private func link(_ title: String, detail: String, label: String, url: String) -> some View {
        SettingsControlRow(title: title, detail: detail) {
            SettingsTextButton(title: label) {
                if let url = URL(string: url) {
                    openURL(url)
                }
            }
        }
    }
}
