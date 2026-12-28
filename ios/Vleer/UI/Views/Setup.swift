import SwiftUI
import UniformTypeIdentifiers
import VleerKit

struct SetupView: View {
    @Environment(Engine.self) private var engine
    @State private var folders: [ScanFolder] = []
    @State private var picking = false
    @State private var addingServer = false

    private var picked: [ScanFolder] {
        folders.filter { $0.path != LocalFolders.documents }
    }

    private var folderSummary: String {
        picked.isEmpty
            ? "Songs on this iPhone"
            : picked.map { LocalFolders.displayName($0.path) }.joined(separator: ", ")
    }

    private var serverSummary: String {
        engine.servers.isEmpty
            ? "Any OpenSubsonic server"
            : engine.servers.map(\.name).joined(separator: ", ")
    }

    var body: some View {
        NavigationStack {
            SettingsPage(title: "Setup", root: true) {
                WelcomeArt()
                SettingsSection(title: "Add your music") {
                    Button {
                        picking = true
                    } label: {
                        SettingsRow(icon: "local", title: "Add music folder", subtitle: folderSummary)
                    }
                    .buttonStyle(SettingsRowStyle())
                    SettingsDivider(inset: SettingsDivider.iconInset)
                    Button {
                        addingServer = true
                    } label: {
                        SettingsRow(icon: "remote", title: "Add server", subtitle: serverSummary)
                    }
                    .buttonStyle(SettingsRowStyle())
                }
                TelemetrySection()
                DesktopButton(
                    title: picked.isEmpty && engine.servers.isEmpty ? "Skip for now" : "Continue",
                    variant: .accent
                ) {
                    engine.finishSetup()
                }
            }
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
            guard case .success(let url) = result else { return }
            engine.folders.add(url, core: engine.core)
            folders = engine.core.scanFolders()
        }
        .sheet(isPresented: $addingServer) {
            ServerFormView(server: nil)
        }
        .task(id: engine.serversVersion) {
            folders = engine.core.scanFolders()
            await engine.refreshServers()
        }
    }
}
