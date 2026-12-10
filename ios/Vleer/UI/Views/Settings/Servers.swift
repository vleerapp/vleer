import SwiftUI
import VleerKit

struct ServersView: View {
    @Environment(Engine.self) private var engine
    @State private var showsAddServer = false

    var body: some View {
        let servers = engine.servers
        SettingsPage(title: "OpenSubsonic") {
            Text("Mixes songs and playlists from Subsonic and OpenSubsonic servers into your library")
                .font(Theme.caption)
                .foregroundStyle(Theme.textSecondary)

            SettingsGroup {
                if servers.isEmpty {
                    Text("No servers connected")
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .padding(Theme.gap)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                ForEach(Array(servers.enumerated()), id: \.element.id) { index, server in
                    NavigationLink(value: server) {
                        ServerRow(server: server, state: engine.serverStates[server.id])
                    }
                    .buttonStyle(SettingsRowStyle())
                    if index < servers.count - 1 {
                        SettingsDivider()
                    }
                }
            }

            VStack(spacing: Theme.gapSmall) {
                DesktopButton(title: "Add server", icon: "plus") {
                    showsAddServer = true
                }
                if !servers.isEmpty {
                    DesktopButton(title: "Sync All", icon: "download") {
                        engine.core.syncAll()
                    }
                }
            }

            SettingsGroup {
                SettingsControlRow(title: "Downloads", detail: usageText) {
                    SettingsTextButton(title: "Remove all") {
                        engine.core.removeAllDownloads()
                    }
                }
            }
        }
        .sheet(isPresented: $showsAddServer) {
            ServerFormView(server: nil)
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

    private var usageText: String {
        guard let usage = engine.downloadUsage else { return "" }
        guard usage.count > 0 else { return "Nothing downloaded yet" }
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
                icon: state?.failed == true ? "warning" : "remote",
                title: server.name,
                subtitle: state?.detail ?? server.url,
                color: state?.failed == true ? Theme.warning : Theme.text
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

    private var current: ServerInfo {
        engine.servers.first { $0.id == server.id } ?? server
    }

    var body: some View {
        let state = engine.serverStates[server.id]
        SettingsPage(title: current.name) {
            SettingsGroup {
                SettingsValueRow(title: "Address", value: current.url)
                SettingsDivider()
                SettingsValueRow(title: "User", value: current.username ?? "None")
                SettingsDivider()
                SettingsValueRow(title: "Songs", value: "\(current.songCount)")
                SettingsDivider()
                SettingsValueRow(title: "Last Synced", value: current.lastSynced ?? "Never")
            }

            if let state {
                Text(state.detail)
                    .font(Theme.caption)
                    .foregroundStyle(state.failed ? Theme.warning : Theme.textSecondary)
                if let ratio = state.ratio {
                    RatioBar(ratio: Double(ratio))
                }
            }

            VStack(spacing: Theme.gapSmall) {
                DesktopButton(title: "Sync", icon: "download") {
                    engine.core.syncServer(serverId: server.id)
                }
                DesktopButton(title: "Edit", icon: "properties") {
                    editing = true
                }
            }

            SettingsGroup {
                SettingsToggleRow(
                    title: "Server scrobbles",
                    detail: "Turn on if this server already forwards your plays to Last.fm or ListenBrainz. Vleer then skips its own submissions for songs from this server",
                    value: current.scrobbles
                ) { value in
                    try? engine.core.setServerScrobbles(serverId: server.id, scrobbles: value)
                }
            }

            DesktopButton(title: "Remove Server", icon: "trash", variant: .destructive) {
                removal = try? engine.core.songsOnlyOnServer(serverId: server.id)
                confirmsRemoval = true
            }
        }
        .confirmationDialog("Remove \(current.name)?", isPresented: $confirmsRemoval, titleVisibility: .visible) {
            Button("Remove Server", role: .destructive) {
                engine.core.removeServer(serverId: server.id)
                engine.pop()
            }
        } message: {
            Text(removalMessage)
        }
        .sheet(isPresented: $editing) {
            ServerFormView(server: current)
                .environment(engine)
        }
        .task(id: engine.serversVersion) {
            while !Task.isCancelled {
                await engine.refreshServers()
                try? await Task.sleep(for: .milliseconds(700))
            }
        }
    }

    private var removalMessage: String {
        guard let removal else { return "Songs from this server leave your library." }
        let base = "Removing it drops \(removal.songs) songs only found here"
        guard removal.used > 0 else { return base }
        return "\(base). \(removal.used) are favorites, pinned or in playlists"
    }
}
