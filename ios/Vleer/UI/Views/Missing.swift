import SwiftUI
import VleerKit

private enum MissingGrouping: String, CaseIterable {
    case none = "None"
    case album = "Album"
    case artist = "Artist"
    case folder = "Folder"

    func key(_ file: MissingFile) -> String {
        switch self {
        case .none: ""
        case .album: file.album.isEmpty ? "Unknown" : file.album
        case .artist: file.artist.isEmpty ? "Unknown" : file.artist
        case .folder: (file.relativePath as NSString).deletingLastPathComponent
        }
    }
}

struct MissingSongsView: View {
    @Environment(Engine.self) private var engine
    let folder: String

    @State private var files: [MissingFile] = []
    @State private var selected: Set<String> = []
    @State private var grouping = MissingGrouping.none
    @State private var query = ""
    @State private var removing = false

    private var visible: [MissingFile] {
        let text = query.trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return files }
        return files.filter { file in
            [file.title, file.artist, file.album, file.path].contains { $0.localizedCaseInsensitiveContains(text) }
        }
    }

    private var groups: [(name: String, files: [MissingFile])] {
        Dictionary(grouping: visible, by: grouping.key)
            .sorted { $0.key < $1.key }
            .map { (name: $0.key.isEmpty ? "/" : $0.key, files: $0.value) }
    }

    var body: some View {
        let shown = visible
        let allSelected = !shown.isEmpty && shown.allSatisfy { selected.contains($0.path) }
        List {
            RootTitle(title: "Missing songs").listRow
            LibrarySearchField(text: $query, prompt: "Search missing songs", reveal: 1)
                .barRow()

            VStack(alignment: .leading, spacing: Theme.gapSmall) {
                Text("\(LocalFolders.displayName(folder)) · \(files.count) song\(files.count == 1 ? "" : "s")")
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                HStack(spacing: Theme.gapSmall) {
                    SettingsTextButton(title: allSelected ? "Deselect all" : "Select all") {
                        toggle(shown.map(\.path))
                    }
                    SettingsMenu(
                        options: MissingGrouping.allCases,
                        selected: grouping,
                        label: { "Group: \($0.rawValue)" }
                    ) { grouping = $0 }
                    if removing {
                        SettingsTextButton(title: "Removing…") {}
                            .disabled(true)
                    } else if !selected.isEmpty {
                        SettingsTextButton(title: "Remove \(selected.count)", color: Theme.destructive) {
                            Task { await remove() }
                        }
                    }
                }
            }
            .barRow(bottom: Theme.gap - Theme.rowPadding)

            if files.isEmpty {
                EmptyState(icon: "songs", title: "No missing songs")
                    .barRow()
            }

            if grouping == .none {
                ForEach(shown) { row($0) }
            } else {
                ForEach(groups, id: \.name) { group in
                    Button {
                        toggle(group.files.map(\.path))
                    } label: {
                        Text("\(group.name) · \(group.files.count)")
                            .font(Theme.body)
                            .foregroundStyle(
                                group.files.allSatisfy { selected.contains($0.path) } ? Theme.accent : Theme.textSecondary
                            )
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .buttonStyle(.plain)
                    .listRow()
                    ForEach(group.files) { row($0) }
                }
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .environment(\.defaultMinListRowHeight, 0)
        .screenBackground()
        .pageTitle("Missing songs")
        .task(id: engine.libraryVersion) {
            await reload()
        }
    }

    private func row(_ file: MissingFile) -> some View {
        let isSelected = selected.contains(file.path)
        return Button {
            toggle([file.path])
        } label: {
            HStack(spacing: Theme.gap) {
                CoverView(imageId: file.imageId, size: Theme.rowArt)
                VStack(alignment: .leading, spacing: 3) {
                    Text(file.title)
                        .font(Theme.body)
                        .foregroundStyle(isSelected ? Theme.accent : Theme.text)
                        .lineLimit(1)
                    Text(file.artist)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                    Text(file.relativePath)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer(minLength: Theme.gapSmall)
                if isSelected {
                    DIcon(name: "check", color: Theme.accent)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRow()
    }

    private func toggle(_ paths: [String]) {
        if paths.allSatisfy({ selected.contains($0) }) {
            selected.subtract(paths)
        } else {
            selected.formUnion(paths)
        }
    }

    private func reload() async {
        let core = engine.core
        let folder = folder
        files = await Task.detached { (try? core.missingFiles(folder: folder)) ?? [] }.value
        selected.formIntersection(files.map(\.path))
    }

    private func remove() async {
        let core = engine.core
        let paths = Array(selected)
        removing = true
        await Task.detached { _ = try? core.forgetMissingFiles(paths: paths) }.value
        removing = false
        selected = []
        await reload()
    }
}
