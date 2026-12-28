import SwiftUI
import VleerKit

struct IntegrationsView: View {
    @Environment(Engine.self) private var engine
    @State private var info: IntegrationsInfo?

    var body: some View {
        SettingsPage(title: "Integrations") {
            if let info {
                if info.lastfmConfigured {
                    LastfmSection(info: info, reload: reload)
                }
                ListenbrainzSection(info: info, reload: reload)
                if info.lastfmConnected || info.listenbrainzConnected {
                    ScrobblePointSection(threshold: Double(info.scrobbleThreshold))
                }
            }
        }
        .onAppear(perform: reload)
    }

    private func reload() {
        info = engine.core.integrations()
    }
}

private struct ScrobblePointSection: View {
    @Environment(Engine.self) private var engine
    @State var threshold: Double
    @State private var text = ""
    @FocusState private var focused: Bool

    private var percent: Int {
        Int((threshold * 100).rounded())
    }

    private func commit() {
        let parsed = Int(text.filter(\.isNumber)) ?? percent
        threshold = Double(max(5, min(100, parsed))) / 100
        text = "\(percent)"
        engine.core.setScrobbleThreshold(threshold: Float(threshold))
    }

    var body: some View {
        SettingsSection(title: "Scrobbling") {
            VStack(spacing: Theme.gap) {
                HStack(spacing: Theme.gap) {
                    SettingsLabel(title: "Scrobble point", detail: "How much of a song must play before it scrobbles")
                    HStack(spacing: 4) {
                        TextField("", text: $text)
                            .keyboardType(.numbersAndPunctuation)
                            .submitLabel(.done)
                            .multilineTextAlignment(.trailing)
                            .focused($focused)
                            .onSubmit { focused = false }
                            .frame(width: 44)
                        Text("%")
                    }
                    .font(Theme.body)
                    .foregroundStyle(Theme.textSecondary)
                    .padding(Theme.gapSmall)
                    .background(Theme.element, in: Capsule())
                    .contentShape(Capsule())
                    .onTapGesture { focused = true }
                }
                Slider(value: $threshold, in: 0.05...1) { editing in
                    if !editing {
                        engine.core.setScrobbleThreshold(threshold: Float(threshold))
                    }
                }
                .tint(Theme.accent)
                .accessibilityLabel("Scrobble point")
            }
            .padding(Theme.gap)
        }
        .onAppear { text = "\(percent)" }
        .onChange(of: threshold) { _, _ in
            if !focused {
                text = "\(percent)"
            }
        }
        .onChange(of: focused) { _, isFocused in
            if !isFocused {
                commit()
            }
        }
    }
}

private struct LastfmSection: View {
    @Environment(Engine.self) private var engine
    @Environment(\.openURL) private var openURL
    let info: IntegrationsInfo
    let reload: () -> Void

    @State private var status: String?
    @State private var connecting: Task<Void, Never>?

    var body: some View {
        SettingsSection(title: "Last.fm") {
            if info.lastfmConnected {
                SettingsControlRow(
                    title: "Disconnect account",
                    detail: info.lastfmUsername.map { "Connected as \($0)" } ?? "Connected"
                ) {
                    SettingsTextButton(title: "Log out") {
                        engine.core.lastfmLogout()
                        reload()
                    }
                }
            } else {
                SettingsControlRow(title: "Connect account", detail: status ?? "Not connected") {
                    SettingsTextButton(
                        title: connecting == nil ? "Connect" : "Connecting…",
                        color: connecting == nil ? Theme.accent : Theme.text
                    ) {
                        connect()
                    }
                }
            }
        }
    }

    private func connect() {
        guard connecting == nil else { return }
        let core = engine.core
        status = "Requesting authorization…"
        connecting = Task {
            defer { connecting = nil }
            let authorization: LastfmAuthorization
            do {
                authorization = try await Task.detached { try core.lastfmAuthorize() }.value
            } catch {
                status = "Error: \(errorText(error))"
                return
            }
            guard let url = URL(string: authorization.url) else { return }
            openURL(url)
            status = "Waiting for authorization in your browser…"
            for _ in 0..<40 {
                try? await Task.sleep(for: .seconds(3))
                if await Task.detached(operation: { core.lastfmComplete(token: authorization.token) }).value {
                    status = nil
                    reload()
                    return
                }
            }
            status = "Error: Authorization timed out"
        }
    }
}

private struct ListenbrainzSection: View {
    @Environment(Engine.self) private var engine
    let info: IntegrationsInfo
    let reload: () -> Void

    @State private var url = ""
    @State private var token = ""
    @State private var status: String?
    @State private var checking = false

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.gapSmall) {
            SettingsHeader(title: "ListenBrainz")
            VStack(alignment: .leading, spacing: Theme.gap) {
                if info.listenbrainzConnected {
                    SettingsGroup {
                        SettingsControlRow(
                            title: "Disconnect account",
                            detail: info.listenbrainzUsername.map { "Connected as \($0)" } ?? "Connected"
                        ) {
                            SettingsTextButton(title: "Log out") {
                                engine.core.listenbrainzLogout()
                                reload()
                            }
                        }
                    }
                } else {
                    SettingsField(
                        title: "Server",
                        detail: "ListenBrainz, Koito or Maloja API URL",
                        prompt: "https://api.listenbrainz.org",
                        text: $url,
                        keyboard: .URL
                    )
                    .onChange(of: url) { _, value in
                        engine.core.setListenbrainzUrl(url: value)
                    }
                    SettingsField(title: "User token", prompt: "User token", text: $token, secure: true)
                    DesktopButton(title: checking ? "Checking token…" : "Connect", icon: "link", action: connect)
                        .disabled(token.isEmpty || checking)
                    if let status {
                        Text(status)
                            .font(Theme.subtext)
                            .foregroundStyle(Theme.destructive)
                    }
                }
            }
        }
        .onAppear { url = info.listenbrainzUrl }
    }

    private func connect() {
        let core = engine.core
        let token = token
        checking = true
        status = nil
        Task {
            do {
                try await Task.detached { try core.listenbrainzConnect(token: token) }.value
                self.token = ""
                reload()
            } catch {
                status = "Error: \(errorText(error))"
            }
            checking = false
        }
    }
}
