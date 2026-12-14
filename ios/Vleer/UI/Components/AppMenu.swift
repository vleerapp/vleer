import SwiftUI
import UniformTypeIdentifiers
import VleerKit

struct AppMenu: View {
    @Environment(Engine.self) private var engine
    @State private var open = false

    var body: some View {
        Button {
            open = true
        } label: {
            DIcon(name: "account", color: Theme.text)
        }
        .accessibilityLabel("Library and Settings")
        .popover(isPresented: $open) {
            AccountPanel { open = false }
                .environment(engine)
        }
    }
}

private struct AccountPanel: View {
    @Environment(Engine.self) private var engine
    let close: () -> Void

    @State private var folders: [ScanFolder] = []
    @State private var messages: [StatusMessage] = []
    @State private var picking = false
    @State private var addingServer = false

    var body: some View {
        ViewThatFits(in: .vertical) {
            content
            ScrollView { content }
        }
        .frame(width: 310)
        .presentationCompactAdaptation(.popover)
        .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
            guard case .success(let url) = result else { return }
            engine.folders.add(url, core: engine.core)
            folders = engine.core.scanFolders()
        }
        .sheet(isPresented: $addingServer) {
            ServerFormView(server: nil)
                .environment(engine)
        }
        .task {
            while !Task.isCancelled {
                folders = engine.core.scanFolders()
                messages = engine.core.statusMessages()
                await engine.refreshServers()
                try? await Task.sleep(for: .milliseconds(700))
            }
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 0) {
            header("Music Folders")
            ForEach(folders) { folder in
                folderRow(folder)
            }
            row("Add folder", icon: "plus") { picking = true }
            Divider()

            header("Servers")
            ForEach(engine.servers, id: \.id) { server in
                serverRow(server)
            }
            row("Add server", icon: "plus") { addingServer = true }
            Divider()

            row("Refresh Library", icon: "replay") {
                engine.core.rescan()
                engine.core.syncAll()
            }
            ForEach(Array(messages.enumerated()), id: \.offset) { _, message in
                VStack(alignment: .leading, spacing: 4) {
                    Text(message.text)
                        .font(Theme.subtext)
                        .foregroundStyle(message.warning ? Theme.warning : Theme.textSecondary)
                    if let ratio = message.ratio {
                        ProgressView(value: min(max(Double(ratio), 0), 1))
                            .tint(Theme.accent)
                    }
                }
                .padding(.horizontal, Theme.gap)
                .padding(.bottom, Theme.gapSmall)
            }
            Divider()

            row("Settings", icon: "settings") {
                close()
                engine.push(SettingsRoute.root)
            }
        }
        .padding(.vertical, Theme.gapSmall)
    }

    private func header(_ title: String) -> some View {
        Text(title)
            .font(Theme.subtext)
            .foregroundStyle(Theme.textSecondary)
            .padding(.horizontal, Theme.gap)
            .padding(.top, 12)
            .padding(.bottom, 4)
    }

    private func folderRow(_ folder: ScanFolder) -> some View {
        let available = engine.folders.isAvailable(folder.path)
        let missing = folder.missing
        let detail: String? = !available
            ? "This folder cannot be opened"
            : (missing > 0 ? "\(missing) song\(missing == 1 ? "" : "s") missing" : nil)
        return HStack(spacing: 0) {
            row(
                LocalFolders.displayName(folder.path),
                icon: "local",
                detail: detail,
                color: available ? Theme.text : Theme.warning
            ) {
                close()
                engine.push(SettingsRoute.general)
            }
            if folder.path != LocalFolders.documents {
                action("x", label: "Remove folder") {
                    engine.folders.remove(folder.path, core: engine.core)
                    folders = engine.core.scanFolders()
                }
            }
        }
    }

    private func serverRow(_ server: ServerInfo) -> some View {
        let state = engine.serverStates[server.id]
        let failed = state?.failed == true
        return HStack(spacing: 0) {
            row(
                server.name,
                icon: failed ? "warning" : "remote",
                detail: state?.detail ?? server.url,
                color: failed ? Theme.warning : Theme.text
            ) {
                close()
                engine.push(server)
            }
            action("download", label: "Sync server") {
                engine.core.syncServer(serverId: server.id)
            }
        }
    }

    private func row(
        _ title: String,
        icon: String,
        detail: String? = nil,
        color: Color = Theme.text,
        run: @escaping () -> Void
    ) -> some View {
        Button(action: run) {
            HStack(spacing: Theme.gap) {
                DIcon(name: icon, color: color)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(Theme.body)
                        .foregroundStyle(color)
                        .lineLimit(1)
                    if let detail {
                        Text(detail)
                            .font(Theme.subtext)
                            .foregroundStyle(Theme.textSecondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Theme.gap)
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func action(_ icon: String, label: String, run: @escaping () -> Void) -> some View {
        Button(action: run) {
            DIcon(name: icon, color: Theme.textSecondary)
                .frame(width: 48, height: 48)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

extension View {
    func appMenu() -> some View {
        toolbar {
            ToolbarSpacer(.fixed, placement: .topBarTrailing)
            ToolbarItem(placement: .topBarTrailing) {
                AppMenu()
            }
        }
    }
}
