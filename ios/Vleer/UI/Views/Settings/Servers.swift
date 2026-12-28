import SwiftUI
import VleerKit

struct ServersView: View {
    @Environment(Engine.self) private var engine
    @State private var showsAddServer = false
    @State private var showsAddAccount = false

    var body: some View {
        let servers = engine.servers
        let subsonic = servers.filter { $0.kind == .subsonic }
        let accounts = servers.filter { $0.kind == .apple }
        SettingsPage(title: "Sources") {
            SettingsSection(title: "OpenSubsonic") {
                SettingsControlRow(
                    title: "Add server",
                    detail: "Mixes songs and playlists from Subsonic and OpenSubsonic servers into your library"
                ) {
                    SettingsTextButton(title: "Add") {
                        showsAddServer = true
                    }
                }
                ForEach(subsonic, id: \.id) { server in
                    SettingsDivider(inset: Theme.gap)
                    link(server)
                }
            }

            SettingsSection(title: "Apple Music") {
                if accounts.isEmpty {
                    SettingsControlRow(
                        title: "Not signed in",
                        detail: engine.core.applePlayable()
                            ? "Adds your Apple Music library, search and recommendations, and plays its songs"
                            : "Adds your Apple Music library, search and recommendations. Songs cannot be played on this device"
                    ) {
                        SettingsTextButton(title: "Sign in") {
                            showsAddAccount = true
                        }
                    }
                }
                ForEach(Array(accounts.enumerated()), id: \.element.id) { index, server in
                    if index > 0 {
                        SettingsDivider(inset: Theme.gap)
                    }
                    link(server)
                }
            }

            if !servers.isEmpty {
                DesktopButton(title: "Sync All", icon: "download") {
                    engine.core.syncAll()
                }
            }

            if let usage = engine.downloadUsage, usage.count > 0 {
                SettingsGroup {
                    SettingsControlRow(title: "Downloads", detail: usageText(usage)) {
                        SettingsTextButton(title: "Remove all") {
                            engine.core.removeAllDownloads()
                        }
                    }
                }
            }
        }
        .sheet(isPresented: $showsAddServer) {
            ServerFormView(server: nil)
                .environment(engine)
        }
        .sheet(isPresented: $showsAddAccount) {
            AppleFormView(server: nil)
                .environment(engine)
        }
        .task(id: engine.serversVersion) {
            while !Task.isCancelled {
                await engine.refreshServers()
                try? await Task.sleep(for: .milliseconds(700))
            }
        }
        .task(id: engine.libraryVersion + engine.downloadsVersion) {
            await engine.refreshDownloadUsage()
            try? await Task.sleep(for: .milliseconds(600))
            await engine.refreshDownloadUsage()
        }
    }

    private func link(_ server: ServerInfo) -> some View {
        NavigationLink(value: server) {
            ServerRow(server: server, state: engine.serverStates[server.id])
        }
        .buttonStyle(SettingsRowStyle())
    }

    private func usageText(_ usage: DownloadUsage) -> String {
        let megabytes = String(format: "%.1f", Double(usage.bytes) / 1_048_576)
        return "\(usage.count) song\(usage.count == 1 ? "" : "s") · \(megabytes) MB"
    }
}

struct ServerRow: View {
    let server: ServerInfo
    let state: ServerState?

    var body: some View {
        VStack(spacing: 0) {
            SettingsRow(
                icon: state?.failed == true ? "warning" : nil,
                title: server.name,
                subtitle: state?.detail ?? server.url,
                color: state?.failed == true ? Theme.warning : Theme.text,
                badges: SourceBadges(badges: [server.badge], label: server.name)
            )
            if let ratio = state?.ratio {
                RatioBar(ratio: Double(ratio))
            }
        }
    }
}

struct ServerDetailView: View {
    @Environment(Engine.self) private var engine
    let server: ServerInfo
    @State private var removal: ServerOnlySongs?
    @State private var confirmsRemoval = false
    @State private var editing = false
    @State private var scrobbling = false

    private var current: ServerInfo {
        engine.servers.first { $0.id == server.id } ?? server
    }

    var body: some View {
        let state = engine.serverStates[server.id]
        let apple = current.kind == .apple
        SettingsPage(title: current.name) {
            SourceBadgeRow(sources: SourceBadges(badges: [current.badge], label: current.name), large: true)

            SettingsGroup {
                if !apple {
                    SettingsValueRow(title: "Address", value: current.url)
                    SettingsDivider()
                    SettingsValueRow(title: "User", value: current.username ?? "None")
                    SettingsDivider()
                }
                SettingsValueRow(title: "Songs", value: "\(current.songCount)")
                SettingsDivider()
                SettingsValueRow(title: "Last Synced", value: current.lastSynced ?? "Never")
            }

            if let state {
                Text(state.detail)
                    .font(Theme.subtext)
                    .foregroundStyle(state.failed ? Theme.warning : Theme.textSecondary)
                if let ratio = state.ratio {
                    RatioBar(ratio: Double(ratio))
                }
            }

            VStack(spacing: Theme.gapSmall) {
                DesktopButton(title: "Sync", icon: "download") {
                    engine.core.syncServer(serverId: server.id)
                }
                if !apple || state?.failed == true || engine.core.applePlayable() {
                    DesktopButton(title: apple ? "Sign in again" : "Edit", icon: "properties") {
                        editing = true
                    }
                }
            }

            if !apple && (scrobbling || current.scrobbles) {
                SettingsGroup {
                    SettingsToggleRow(
                        title: "Server scrobbles",
                        detail: "Turn on if this server already sends your plays to Last.fm or ListenBrainz, so they are not counted twice",
                        value: current.scrobbles
                    ) { value in
                        try? engine.core.setServerScrobbles(serverId: server.id, scrobbles: value)
                    }
                }
            }

            DesktopButton(title: removeLabel, icon: "trash", variant: .destructive) {
                removal = try? engine.core.songsOnlyOnServer(serverId: server.id)
                confirmsRemoval = true
            }
        }
        .confirmationDialog(removeQuestion, isPresented: $confirmsRemoval, titleVisibility: .visible) {
            Button(removeLabel, role: .destructive) {
                engine.core.removeServer(serverId: server.id)
                engine.pop()
            }
        } message: {
            Text(removalMessage)
        }
        .onAppear {
            let integrations = engine.core.integrations()
            scrobbling = integrations.lastfmConnected || integrations.listenbrainzConnected
        }
        .sheet(isPresented: $editing) {
            if apple {
                AppleFormView(server: current)
                    .environment(engine)
            } else {
                ServerFormView(server: current)
                    .environment(engine)
            }
        }
        .task(id: engine.serversVersion) {
            while !Task.isCancelled {
                await engine.refreshServers()
                try? await Task.sleep(for: .milliseconds(700))
            }
        }
    }

    private var removeLabel: String {
        current.kind == .apple ? "Sign Out" : "Remove Server"
    }

    private var removeQuestion: String {
        current.kind == .apple ? "Sign out of Apple Music?" : "Remove \(current.name)?"
    }

    private var removalMessage: String {
        guard let removal else { return "Songs only found here leave your library" }
        let songs = "\(removal.songs) \(removal.songs == 1 ? "song" : "songs")"
        let base = "\(songs) only found here will leave your library"
        guard removal.used > 0 else { return base }
        return "\(base). \(removal.used) of them are favorites, pinned or in playlists"
    }
}
