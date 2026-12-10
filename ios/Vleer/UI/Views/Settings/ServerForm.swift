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
    @State private var allowPlainPassword: Bool
    @State private var state = ConnectState.idle

    init(server: ServerInfo?) {
        self.server = server
        _name = State(initialValue: server?.name ?? "")
        _url = State(initialValue: server?.url ?? "")
        _username = State(initialValue: server?.username ?? "")
        _allowPlainPassword = State(initialValue: server?.auth == "password")
    }

    private var title: String {
        server == nil ? "Add Server" : "Edit Server"
    }

    private var usesApiKey: Bool {
        server?.auth == "apikey"
    }

    private var isConnecting: Bool {
        if case .connecting = state { return true }
        return false
    }

    private var isIncomplete: Bool {
        guard server == nil else { return url.isEmpty }
        return url.isEmpty || (apiKey.isEmpty && (username.isEmpty || password.isEmpty))
    }

    var body: some View {
        NavigationStack {
            SettingsPage(title: title) {
                SettingsField(title: "Name", detail: "Shown in this list and when you hover a song's source icon", prompt: "Defaults to the address", text: $name)
                SettingsField(
                    title: "Address",
                    detail: server == nil
                        ? "Any Subsonic or OpenSubsonic server"
                        : "To use another address, remove this server and add it again",
                    prompt: "https://music.example.com",
                    text: $url,
                    keyboard: .URL
                )
                .disabled(server != nil)
                SettingsField(title: "Username", detail: "Not needed with an API key", prompt: "Username", text: $username)
                SettingsField(
                    title: "Password",
                    detail: "Not needed with an API key",
                    prompt: server != nil && !usesApiKey ? "Leave empty to keep" : "Password",
                    text: $password,
                    secure: true
                )
                SettingsField(
                    title: "API key",
                    detail: "Optional, if your server supports it",
                    prompt: usesApiKey ? "Leave empty to keep" : "API key",
                    text: $apiKey,
                    secure: true
                )
                SettingsGroup {
                    SettingsToggleRow(
                        title: "Allow plain password login",
                        detail: "Only for servers without token login. Your password is sent readably, so use https",
                        value: allowPlainPassword
                    ) { value in
                        allowPlainPassword = value
                    }
                }
                DesktopButton(
                    title: isConnecting ? "Connecting…" : (server == nil ? "Connect" : "Save"),
                    icon: "link",
                    variant: .accent,
                    action: connect
                )
                .disabled(isIncomplete || isConnecting)
                if case .failed(let message) = state {
                    Text("Error: \(message)")
                        .font(Theme.secondary)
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
                username: username,
                password: password,
                apiKey: apiKey,
                allowPlainPassword: allowPlainPassword
            )
        )
    }
}
