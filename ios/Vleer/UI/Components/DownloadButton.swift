import SwiftUI
import VleerKit

struct DownloadButton: View {
    @Environment(Engine.self) private var engine
    let songIds: [String]
    let size: CGFloat

    @State private var state = DownloadState.unavailable

    private var token: Token {
        Token(library: engine.libraryVersion, downloads: engine.downloadsVersion, songIds: songIds)
    }

    private struct Token: Equatable {
        let library: Int
        let downloads: Int
        let songIds: [String]
    }

    var body: some View {
        Group {
            switch state {
            case .unavailable:
                EmptyView()
            case .available:
                Button(action: start) {
                    face { DIcon(name: "download", color: Theme.text) }
                }
                .accessibilityLabel("Download")
            case .pending(let downloaded, let pending):
                Button(action: cancelPending) {
                    face { progress(downloaded: downloaded, pending: pending) }
                }
                .accessibilityLabel("Cancel downloads")
            case .downloaded:
                Button(action: removeAll) {
                    face { DIcon(name: "download-off", color: Theme.destructive) }
                }
                .accessibilityLabel("Remove downloads")
            }
        }
        .buttonStyle(.glass)
        .buttonBorderShape(.circle)
        .onAppear {
            if case .unavailable = state {
                state = engine.core.downloadState(songIds: songIds)
            }
        }
        .task(id: token) {
            let core = engine.core
            let ids = songIds
            let next = await Task.detached { core.downloadState(songIds: ids) }.value
            if !Task.isCancelled {
                state = next
            }
        }
    }

    private func face<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        content()
            .frame(width: size, height: size)
    }

    private func progress(downloaded: UInt32, pending: UInt32) -> some View {
        let active = engine.currentDownload.map(songIds.contains) ?? false
        let total = Double(downloaded + pending)
        let value = total > 0 ? (Double(downloaded) + (active ? engine.downloadRatio : 0)) / total : 0
        return ZStack {
            ProgressRing(progress: value, size: 28)
            Rectangle()
                .fill(Theme.text)
                .frame(width: 8, height: 8)
        }
    }

    private func start() {
        state = .pending(downloaded: 0, pending: UInt32(songIds.count))
        engine.downloadSongs(songIds)
    }

    private func cancelPending() {
        engine.removeSongDownloads(songIds.filter(engine.pendingDownloads.contains))
    }

    private func removeAll() {
        engine.removeSongDownloads(songIds)
    }
}
