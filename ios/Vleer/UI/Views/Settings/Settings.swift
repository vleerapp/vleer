import SwiftUI
import VleerKit

enum SettingsRoute: Hashable {
    case general
    case appearance
    case playback
    case equalizer
    case servers
    case privacy
    case integrations
    case about
    case missing(String)
}

struct SettingsView: View {
    @Environment(Engine.self) private var engine
    var body: some View {
        let servers = engine.servers
        return NavigationStack(path: engine.pathBinding(.settings)) {
            SettingsPage(title: "Settings", root: true) {
                VStack(spacing: 0) {
                    StatusList()

                    SettingsGroup {
                        link(.general, icon: "library", title: "General")
                        SettingsDivider()
                        link(.appearance, icon: "note", title: "Appearance")
                    }
                }

                SettingsGroup {
                    link(.playback, icon: "play", title: "Playback")
                    SettingsDivider()
                    link(.equalizer, icon: "settings", title: "Equalizer", subtitle: "Parametric, 10 bands")
                }

                SettingsGroup {
                    link(
                        .servers,
                        icon: "remote",
                        title: "OpenSubsonic",
                        subtitle: servers.isEmpty ? "None connected" : "\(servers.count) connected"
                    )
                }

                SettingsGroup {
                    link(.privacy, icon: "check", title: "Privacy")
                    SettingsDivider()
                    link(.integrations, icon: "link", title: "Integrations")
                }

                SettingsGroup {
                    link(.about, icon: "properties", title: "About")
                }
            }
            .navigationDestination(for: SettingsRoute.self) { route in
                switch route {
                case .general: GeneralView()
                case .appearance: AppearanceView()
                case .playback: PlaybackView()
                case .equalizer: EqualizerView()
                case .servers: ServersView()
                case .privacy: PrivacyView()
                case .integrations: IntegrationsView()
                case .about: AboutView()
                case .missing(let folder): MissingSongsView(folder: folder)
                }
            }
            .navigationDestination(for: ServerInfo.self) { ServerDetailView(server: $0) }
            .routes()
        }
        .task(id: engine.serversVersion) {
            await engine.refreshServers()
        }
    }

    private func link(_ route: SettingsRoute, icon: String, title: String, subtitle: String? = nil) -> some View {
        NavigationLink(value: route) {
            SettingsRow(icon: icon, title: title, subtitle: subtitle)
        }
        .buttonStyle(SettingsRowStyle())
    }
}

struct StatusList: View {
    @Environment(Engine.self) private var engine
    @State private var messages: [StatusMessage] = []

    var body: some View {
        VStack(spacing: 0) {
            if !messages.isEmpty {
                SettingsGroup {
                    ForEach(Array(messages.enumerated()), id: \.offset) { _, message in
                        VStack(alignment: .leading, spacing: Theme.gapSmall) {
                            Text(message.text)
                                .font(Theme.caption)
                                .foregroundStyle(message.warning ? Theme.warning : Theme.text)
                            if let ratio = message.ratio {
                                RatioBar(ratio: Double(ratio))
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, Theme.gap)
                        .padding(.vertical, 12)
                    }
                }
                .padding(.bottom, Theme.gap)
            }
        }
        .task {
            while !Task.isCancelled {
                messages = engine.core.statusMessages()
                try? await Task.sleep(for: .milliseconds(700))
            }
        }
    }
}

struct RatioBar: View {
    let ratio: Double

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Rectangle().fill(Theme.elementHover)
                Rectangle()
                    .fill(Theme.accent)
                    .frame(width: proxy.size.width * min(max(ratio, 0), 1))
            }
        }
        .frame(height: 2)
    }
}
