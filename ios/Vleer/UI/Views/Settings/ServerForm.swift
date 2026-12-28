import SwiftUI
import VleerKit

struct ServerFormView: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    let server: ServerInfo?

    @State private var name: String
    @State private var url: String
    @State private var username: String
    @State private var password = ""
    @State private var apiKey = ""
    @State private var usesApiKey: Bool
    @State private var allowPlainPassword: Bool
    @State private var state = ConnectState.idle

    init(server: ServerInfo?) {
        self.server = server
        _name = State(initialValue: server?.name ?? "")
        _url = State(initialValue: server?.url ?? "")
        _username = State(initialValue: server?.username ?? "")
        _usesApiKey = State(initialValue: server?.auth == "apikey")
        _allowPlainPassword = State(initialValue: server?.auth == "password")
    }

    private var title: String {
        server == nil ? "Add Server" : "Edit Server"
    }

    private var savedApiKey: Bool {
        server?.auth == "apikey"
    }

    private var savedPassword: Bool {
        server != nil && !savedApiKey
    }

    private var needsPlainPassword: Bool {
        if case .failed(_, let needsPlainPassword) = state { return needsPlainPassword }
        return false
    }

    private var isConnecting: Bool {
        if case .connecting = state { return true }
        return false
    }

    private var isIncomplete: Bool {
        if url.isEmpty { return true }
        if usesApiKey { return apiKey.isEmpty && !savedApiKey }
        return username.isEmpty || (password.isEmpty && !savedPassword)
    }

    var body: some View {
        NavigationStack {
            SettingsPage(title: title) {
                if server == nil {
                    SettingsField(
                        title: "Address",
                        detail: "Any Subsonic or OpenSubsonic server",
                        prompt: "https://music.example.com",
                        text: $url,
                        keyboard: .URL
                    )
                }
                SettingsField(title: "Name", detail: "Shown on the source badge", prompt: "Defaults to the address", text: $name)
                SettingsGroup {
                    SettingsControlRow(title: "Sign in with") {
                        SettingsMenu(
                            options: [false, true],
                            selected: usesApiKey,
                            label: { $0 ? "API key" : "Password" }
                        ) { usesApiKey = $0 }
                    }
                }
                if usesApiKey {
                    SettingsField(
                        title: "API key",
                        prompt: savedApiKey ? "Leave empty to keep" : "API key",
                        text: $apiKey,
                        secure: true
                    )
                } else {
                    SettingsField(title: "Username", prompt: "Username", text: $username)
                    SettingsField(
                        title: "Password",
                        prompt: savedPassword ? "Leave empty to keep" : "Password",
                        text: $password,
                        secure: true
                    )
                    if needsPlainPassword || allowPlainPassword {
                        SettingsGroup {
                            SettingsToggleRow(
                                title: "Allow plain password login",
                                detail: "This server needs your password sent readably, so use https",
                                value: allowPlainPassword
                            ) { value in
                                allowPlainPassword = value
                            }
                        }
                    }
                }
                DesktopButton(
                    title: isConnecting ? "Connecting…" : (server == nil ? "Connect" : "Save"),
                    icon: "link",
                    variant: .accent,
                    action: connect
                )
                .disabled(isIncomplete || isConnecting)
                if case .failed(let message, _) = state {
                    Text("Error: \(message)")
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.destructive)
                }
            }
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

    private func connect() {
        state = .connecting
        engine.core.saveServer(
            serverId: server?.id,
            draft: ServerDraft(
                name: name,
                url: url,
                username: usesApiKey ? "" : username,
                password: usesApiKey ? "" : password,
                apiKey: usesApiKey ? apiKey : "",
                allowPlainPassword: !usesApiKey && allowPlainPassword
            )
        )
    }
}

struct AppleFormView: View {
    @Environment(Engine.self) private var engine
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    let server: ServerInfo?

    @State private var withToken: Bool
    @State private var email: String
    @State private var password = ""
    @State private var token = ""
    @State private var state = ConnectState.idle

    init(server: ServerInfo?) {
        self.server = server
        _email = State(initialValue: server?.username ?? "")
        _withToken = State(initialValue: false)
    }

    private var playable: Bool {
        engine.core.applePlayable()
    }

    private var isConnecting: Bool {
        if case .connecting = state { return true }
        return false
    }

    private var tokenMode: Bool {
        withToken || !playable
    }

    private var canConnect: Bool {
        if isConnecting { return false }
        if tokenMode { return !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        let saved = server != nil
        return !email.trimmingCharacters(in: .whitespaces).isEmpty && (!password.isEmpty || saved)
    }

    var body: some View {
        NavigationStack {
            SettingsPage(title: "Apple Music") {
                if playable {
                    SettingsGroup {
                        SettingsControlRow(title: "Sign in with") {
                            SettingsMenu(
                                options: [false, true],
                                selected: withToken,
                                label: { $0 ? "Music token" : "Email" }
                            ) { withToken = $0 }
                        }
                    }
                }
                if tokenMode {
                    DesktopButton(
                        title: "Open website",
                        icon: "link",
                        action: {
                            if let url = URL(string: "https://music.apple.com") { openURL(url) }
                        }
                    )
                    Text("Sign in there on a computer, open the browser's developer tools and copy the media-user-token cookie")
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                    SettingsField(
                        title: "Music token",
                        detail: "Paste the copied value here",
                        prompt: "media-user-token",
                        text: $token,
                        secure: true
                    )
                } else {
                    SettingsField(
                        title: "Email",
                        detail: "The one you use for Apple Music",
                        prompt: "name@example.com",
                        text: $email,
                        keyboard: .emailAddress
                    )
                    SettingsField(
                        title: "Password",
                        detail: "Apple may ask you for a verification code",
                        prompt: server == nil ? "Password" : "Leave empty to keep",
                        text: $password,
                        secure: true
                    )
                }
                DesktopButton(
                    title: isConnecting ? (tokenMode ? "Connecting…" : "Signing in…") : (tokenMode ? "Connect" : "Sign in"),
                    icon: "link",
                    variant: .accent,
                    action: connect
                )
                .disabled(!canConnect)
                if case .failed(let message, _) = state {
                    Text("Error: \(message)")
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.destructive)
                } else {
                    Text("Signs in and downloads your library")
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel") {
                        engine.core.resetConnectState()
                        dismiss()
                    }
                }
            }
        }
        .onAppear {
            engine.core.resetConnectState()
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

    private func connect() {
        state = .connecting
        if tokenMode {
            engine.core.connectApple(serverId: server?.id, musicToken: token)
        } else {
            engine.core.connectAppleAccount(
                serverId: server?.id,
                appleId: email.trimmingCharacters(in: .whitespaces),
                password: password
            )
        }
    }
}
