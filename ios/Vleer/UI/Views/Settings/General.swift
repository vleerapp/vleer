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
                SettingsControlRow(title: "Add music folder") {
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
                    detail: "Rechecks every file in your music folders"
                ) {
                    SettingsTextButton(title: "Scan") {
                        engine.core.forceRescan()
                    }
                }
                SettingsDivider()
                SettingsControlRow(
                    title: "Refetch metadata",
                    detail: "Refreshes song, album and artist details and artwork"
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
        return VStack(alignment: .leading, spacing: Theme.gapSmall) {
            HStack(spacing: Theme.gap) {
                SourceBadgeRow(sources: SourceBadges(badges: [localBadge()], label: localBadge().name))
                Text(LocalFolders.displayName(folder.path))
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            if !available {
                Text("This folder cannot be opened")
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.warning)
            } else if let detail = folderDetail(folder) {
                Text(detail)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
            }
            HStack(spacing: Theme.gapSmall) {
                Spacer(minLength: 0)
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
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, Theme.gap)
    }

    private func folderDetail(_ folder: ScanFolder) -> String? {
        guard folder.missing > 0 else { return nil }
        return "\(folder.missing) song\(folder.missing == 1 ? "" : "s") missing from disk"
    }
}
