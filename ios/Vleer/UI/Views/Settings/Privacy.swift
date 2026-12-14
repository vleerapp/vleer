import SwiftUI
import VleerKit

struct PrivacyView: View {
    var body: some View {
        SettingsPage(title: "Privacy") {
            TelemetrySection()
        }
    }
}

struct TelemetrySection: View {
    @Environment(Engine.self) private var engine
    @Environment(\.openURL) private var openURL
    @State private var telemetry = false

    var body: some View {
        SettingsSection(title: "Telemetry") {
            SettingsToggleRow(
                title: "Share usage statistics",
                detail: "Sends only OS, app version and song count",
                value: telemetry
            ) { value in
                telemetry = value
                engine.core.setTelemetryEnabled(enabled: value)
            }
            SettingsDivider()
            SettingsControlRow(title: "View public dashboard", detail: "See exactly what is shared") {
                SettingsTextButton(title: "Open") {
                    if let url = URL(string: "https://vleer.app/stats") {
                        openURL(url)
                    }
                }
            }
        }
        .onAppear { telemetry = engine.core.telemetryEnabled() }
    }
}
