import SwiftUI
import UniformTypeIdentifiers
import VleerKit

struct AppMenu: View {
    var body: some View {
        DIcon(name: "account", color: Theme.text)
            .accessibilityHidden(true)
    }
}

extension View {
    func appMenu(hidden: Bool = false) -> some View {
        toolbar {
            if !hidden {
                ToolbarItem(placement: .topBarTrailing) {
                    AppMenu()
                }
            }
        }
    }
}

struct AccountButton: View {
    @Environment(Engine.self) private var engine
    @State private var folders: [ScanFolder] = []
    @State private var messages: [StatusMessage] = []
    @State private var picking = false
    @State private var addingServer = false

    var body: some View {
        Menu {
            Section("Music Folders") {
                ForEach(folders) { folder in
                    folderMenu(folder)
                }
                Button {
                    picking = true
                } label: {
                    MenuLabel("Add Folder", "plus")
                }
            }
            Section("Servers") {
                ForEach(engine.servers, id: \.id) { server in
                    serverMenu(server)
                }
                Button {
                    addingServer = true
                } label: {
                    MenuLabel("Add Server", "plus")
                }
            }
            Section {
                Button {
                    engine.core.rescan()
                    engine.core.syncAll()
                } label: {
                    Text("Refresh Library")
                    if let status = messages.first {
                        Text(status.text)
                    }
                    Image(uiImage: MenuLabel.image("replay", color: Theme.text))
                }
            }
            Section {
                Button {
                    engine.push(SettingsRoute.root)
                } label: {
                    MenuLabel("Settings", "settings")
                }
            }
        } label: {
            DIcon(name: "account", color: Theme.text)
                .frame(width: 36, height: 36)
                .padding(4)
                .contentShape(Circle())
        }
        .glassEffect(.regular.interactive(), in: .circle)
        .accessibilityLabel("Library and Settings")
        .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
            guard case .success(let url) = result else { return }
            engine.folders.add(url, core: engine.core)
            folders = engine.core.scanFolders()
        }
        .sheet(isPresented: $addingServer) {
            ServerFormView(server: nil)
                .environment(engine)
        }
        .task(id: engine.libraryVersion) {
            await engine.refreshServers()
        }
        .task {
            let core = engine.core
            while !Task.isCancelled {
                let next = await Task.detached { (core.scanFolders(), core.statusMessages()) }.value
                if Task.isCancelled { return }
                (folders, messages) = next
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    private func folderMenu(_ folder: ScanFolder) -> some View {
        let available = engine.folders.isAvailable(folder.path)
        let missing = folder.missing
        let detail: String? = !available
            ? "This folder cannot be opened"
            : (missing > 0 ? "\(missing) song\(missing == 1 ? "" : "s") missing" : nil)
        return Menu {
            Button {
                engine.push(SettingsRoute.general)
            } label: {
                MenuLabel("Show in Settings", "settings")
            }
            if folder.path != LocalFolders.documents {
                Button(role: .destructive) {
                    engine.folders.remove(folder.path, core: engine.core)
                    folders = engine.core.scanFolders()
                } label: {
                    MenuLabel("Remove Folder", "x", destructive: true)
                }
            }
        } label: {
            Text(LocalFolders.displayName(folder.path))
            Text(detail ?? localBadge().name)
            Image(uiImage: MenuLabel.image(available ? localBadge().icon : "warning", color: available ? localBadge().tint : Theme.warning))
        }
    }

    private func serverMenu(_ server: ServerInfo) -> some View {
        let state = engine.serverStates[server.id]
        let failed = state?.failed == true
        let icon = server.kind == .apple ? "apple" : "remote"
        return Menu {
            Button {
                engine.push(server)
            } label: {
                MenuLabel("Show Server", icon)
            }
            Button {
                engine.core.syncServer(serverId: server.id)
            } label: {
                MenuLabel("Sync Now", "download")
            }
        } label: {
            Text(server.name)
            Text(state?.detail ?? server.url)
            Image(uiImage: MenuLabel.image(failed ? "warning" : icon, color: failed ? Theme.warning : server.badge.tint))
        }
    }
}
