import SwiftUI
import VleerKit

enum SettingsRoute: Hashable {
    case servers
    case equalizer
    case about
}

struct SettingsGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            content()
        }
        .frame(maxWidth: .infinity)
        .background(Theme.element)
    }
}

struct SettingsDivider: View {
    var body: some View {
        Rectangle()
            .fill(Theme.elementHover)
            .frame(height: 1)
            .padding(.leading, Theme.gap + Theme.icon + Theme.gap)
    }
}

struct SettingsRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Theme.elementHover : Color.clear)
    }
}

struct SettingsRow: View {
    let icon: String
    let title: String
    var subtitle: String?
    var color: Color = Theme.text
    var showsArrow = true

    var body: some View {
        HStack(spacing: Theme.gap) {
            DIcon(name: icon, color: color)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(subtitle == nil ? Theme.body : Theme.itemTitle)
                    .foregroundStyle(color)
                    .lineLimit(1)
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.itemSubtitle)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: Theme.gapSmall)
            if showsArrow {
                DIcon(name: "arrow-right", color: Theme.textMuted)
            }
        }
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, 12)
        .frame(minHeight: 56)
        .contentShape(Rectangle())
    }
}

struct SettingsValueRow: View {
    let title: String
    let value: String

    var body: some View {
        HStack(spacing: Theme.gap) {
            Text(title)
                .font(Theme.body)
                .foregroundStyle(Theme.text)
            Spacer(minLength: Theme.gapSmall)
            Text(value)
                .font(Theme.itemSubtitle)
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(1)
        }
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, 12)
        .frame(minHeight: 48)
    }
}

struct SettingsView: View {
    @Environment(Engine.self) private var engine
    @State private var servers: [ServerInfo] = []

    var body: some View {
        NavigationStack(path: engine.pathBinding(.settings)) {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.gap) {
                    RootTitle(title: "Settings")
                        .padding(.vertical, Theme.gapSmall)

                    SettingsGroup {
                        NavigationLink(value: SettingsRoute.servers) {
                            SettingsRow(
                                icon: "link",
                                title: "Servers",
                                subtitle: servers.isEmpty ? "None connected" : "\(servers.count) connected"
                            )
                        }
                        .buttonStyle(SettingsRowStyle())
                    }

                    SettingsGroup {
                        NavigationLink(value: SettingsRoute.equalizer) {
                            SettingsRow(icon: "settings", title: "Equalizer", subtitle: "Parametric, 10 bands")
                        }
                        .buttonStyle(SettingsRowStyle())
                    }

                    SettingsGroup {
                        NavigationLink(value: SettingsRoute.about) {
                            SettingsRow(icon: "properties", title: "About")
                        }
                        .buttonStyle(SettingsRowStyle())
                    }
                }
                .padding(.horizontal, Theme.margin)
            }
            .screenBackground()
            .rootTitle("Settings")
            .navigationDestination(for: SettingsRoute.self) { route in
                switch route {
                case .servers: ServersView()
                case .equalizer: EqualizerView()
                case .about: AboutView()
                }
            }
            .navigationDestination(for: ServerInfo.self) { ServerDetailView(server: $0) }
            .routes()
        }
        .task(id: engine.serversVersion) {
            let core = engine.core
            servers = (try? await Task.detached { try core.servers() }.value) ?? []
        }
    }
}

struct ServersView: View {
    @Environment(Engine.self) private var engine
    @State private var servers: [ServerInfo] = []
    @State private var showsAddServer = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                RootTitle(title: "Servers")
                    .padding(.vertical, Theme.gapSmall)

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
                            SettingsRow(icon: "remote", title: server.name, subtitle: server.url)
                        }
                        .buttonStyle(SettingsRowStyle())
                        if index < servers.count - 1 {
                            SettingsDivider()
                        }
                    }
                }

                SettingsGroup {
                    Button {
                        showsAddServer = true
                    } label: {
                        SettingsRow(icon: "plus", title: "Add Server", showsArrow: false)
                    }
                    .buttonStyle(SettingsRowStyle())
                    if !servers.isEmpty {
                        SettingsDivider()
                        Button {
                            engine.core.syncAll()
                        } label: {
                            SettingsRow(icon: "download", title: "Sync All", showsArrow: false)
                        }
                        .buttonStyle(SettingsRowStyle())
                    }
                }
            }
            .padding(.horizontal, Theme.margin)
        }
        .screenBackground()
        .pageTitle("Servers")
        .sheet(isPresented: $showsAddServer) {
            AddServerView()
                .environment(engine)
        }
        .task(id: engine.serversVersion) {
            let core = engine.core
            servers = (try? await Task.detached { try core.servers() }.value) ?? []
        }
    }
}

struct ServerDetailView: View {
    @Environment(Engine.self) private var engine
    let server: ServerInfo
    @State private var confirmsRemoval = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                RootTitle(title: server.name)
                    .padding(.vertical, Theme.gapSmall)

                SettingsGroup {
                    SettingsValueRow(title: "Address", value: server.url)
                    SettingsDivider()
                    SettingsValueRow(title: "User", value: server.username ?? "None")
                    SettingsDivider()
                    SettingsValueRow(title: "Songs", value: "\(server.songCount)")
                    SettingsDivider()
                    SettingsValueRow(title: "Last Synced", value: server.lastSynced ?? "Never")
                }

                SettingsGroup {
                    Button {
                        engine.core.syncAll()
                    } label: {
                        SettingsRow(icon: "download", title: "Sync Now", showsArrow: false)
                    }
                    .buttonStyle(SettingsRowStyle())
                }

                SettingsGroup {
                    Button {
                        confirmsRemoval = true
                    } label: {
                        SettingsRow(icon: "trash", title: "Remove Server", color: Theme.destructive, showsArrow: false)
                    }
                    .buttonStyle(SettingsRowStyle())
                }
            }
            .padding(.horizontal, Theme.margin)
        }
        .screenBackground()
        .pageTitle(server.name)
        .confirmationDialog("Remove \(server.name)?", isPresented: $confirmsRemoval, titleVisibility: .visible) {
            Button("Remove Server", role: .destructive) {
                engine.core.removeServer(serverId: server.id)
                engine.pop()
            }
        } message: {
            Text("Songs from this server leave your library.")
        }
    }
}

struct AboutView: View {
    private var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        return "\(short) (\(build))"
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                RootTitle(title: "About")
                    .padding(.vertical, Theme.gapSmall)

                SettingsGroup {
                    SettingsValueRow(title: "App", value: "Vleer")
                    SettingsDivider()
                    SettingsValueRow(title: "Version", value: version)
                }

                Text("Music, but without the subscription.")
                    .font(Theme.itemSubtitle)
                    .foregroundStyle(Theme.textSecondary)
            }
            .padding(.horizontal, Theme.margin)
        }
        .screenBackground()
        .pageTitle("About")
    }
}

struct AddServerView: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var url = ""
    @State private var username = ""
    @State private var password = ""
    @State private var state = ConnectState.idle

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Theme.gap) {
                    RootTitle(title: "Add Server")
                    field("Name", text: $name)
                    field("Server URL", text: $url, keyboard: .URL)
                    field("Username", text: $username)
                    field("Password", text: $password, secure: true)
                    DesktopButton(
                        title: isConnecting ? "Connecting" : "Connect",
                        icon: "link",
                        variant: .accent
                    ) {
                        connect()
                    }
                    .disabled(url.isEmpty || username.isEmpty || isConnecting)
                    if case .failed(let message) = state {
                        Text(message)
                            .font(Theme.secondary)
                            .foregroundStyle(Theme.destructive)
                    }
                }
                .padding(.horizontal, Theme.margin)
                .padding(.top, Theme.margin)
            }
            .screenBackground()
            .pageTitle("Add Server")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        engine.core.resetConnectState()
                        dismiss()
                    }
                }
            }
        }
        .task(id: isConnecting) {
            guard isConnecting else { return }
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(300))
                state = engine.core.connectState()
                if case .connected = state {
                    engine.core.resetConnectState()
                    dismiss()
                    return
                }
                if case .failed = state { return }
            }
        }
    }

    private func field(
        _ title: String,
        text: Binding<String>,
        keyboard: UIKeyboardType = .default,
        secure: Bool = false
    ) -> some View {
        VStack(alignment: .leading, spacing: Theme.gapSmall) {
            Text(title).font(Theme.secondary).foregroundStyle(Theme.textSecondary)
            Group {
                if secure {
                    SecureField("", text: text)
                } else {
                    TextField("", text: text)
                        .keyboardType(keyboard)
                }
            }
            .font(Theme.body)
            .foregroundStyle(Theme.text)
            .textInputAutocapitalization(.never)
            .autocorrectionDisabled()
            .padding(Theme.gap)
            .background(Theme.element)
        }
    }

    private var isConnecting: Bool {
        if case .connecting = state { return true }
        return false
    }

    private func connect() {
        state = .connecting
        engine.core.addServer(
            name: name.isEmpty ? url : name,
            url: url,
            username: username,
            password: password
        )
    }
}
