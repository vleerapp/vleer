import SwiftUI
import UniformTypeIdentifiers
import VleerKit

struct GeneralView: View {
    @Environment(Engine.self) private var engine
    @State private var folders: [ScanFolder] = []
    @State private var picking = false
    @State private var replacing: String?

    var body: some View {
        SettingsPage(title: "General") {
            SettingsSection(title: "Library") {
                SettingsControlRow(title: "Add music folder", detail: "Vleer scans these folders for songs") {
                    SettingsTextButton(title: "Add folder") {
                        replacing = nil
                        picking = true
                    }
                }
                ForEach(folders) { folder in
                    SettingsDivider()
                    row(folder)
                }
            }

            SettingsGroup {
                SettingsControlRow(
                    title: "Force full scan",
                    detail: "Reads every file in your folders again, even if it has not changed. Runs in the background"
                ) {
                    SettingsTextButton(title: "Scan") {
                        engine.core.forceRescan()
                    }
                }
                SettingsDivider()
                SettingsControlRow(
                    title: "Refetch metadata",
                    detail: "Downloads song, album and artist info, genres and artwork from OpenMusicMetadata again for your whole library. Runs in the background and can take a while"
                ) {
                    SettingsTextButton(title: "Refetch") {
                        engine.core.refetchMetadata()
                    }
                }
            }

            StatusList()
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.folder]) { result in
            guard case .success(let url) = result else { return }
            if let replacing {
                Task {
                    await engine.folders.replace(replacing, with: url, core: engine.core)
                    folders = engine.core.scanFolders()
                }
            } else {
                engine.folders.add(url, core: engine.core)
                folders = engine.core.scanFolders()
            }
        }
        .task(id: engine.libraryVersion) {
            while !Task.isCancelled {
                folders = engine.core.scanFolders()
                try? await Task.sleep(for: .seconds(1))
            }
        }
    }

    private func row(_ folder: ScanFolder) -> some View {
        let removable = folder.path != LocalFolders.documents
        let available = engine.folders.isAvailable(folder.path)
        return SettingsControlRow(
            title: LocalFolders.displayName(folder.path),
            detail: available ? folderDetail(folder) : "This folder cannot be opened"
        ) {
            if folder.missing > 0 && available {
                NavigationLink(value: SettingsRoute.missing(folder.path)) {
                    SettingsIconLabel(icon: "warning", color: Theme.warning)
                }
                .buttonStyle(.glass)
                .buttonBorderShape(.circle)
                .accessibilityLabel("Missing songs")
            }
            if removable {
                SettingsTextButton(title: "Replace") {
                    replacing = folder.path
                    picking = true
                }
                Button {
                    engine.folders.remove(folder.path, core: engine.core)
                    folders = engine.core.scanFolders()
                } label: {
                    SettingsIconLabel(icon: "x")
                }
                .buttonStyle(.glass)
                .buttonBorderShape(.circle)
                .accessibilityLabel("Remove folder")
            }
        }
    }

    private func folderDetail(_ folder: ScanFolder) -> String? {
        guard folder.missing > 0 else { return nil }
        return "\(folder.missing) song\(folder.missing == 1 ? "" : "s") missing from disk"
    }
}
