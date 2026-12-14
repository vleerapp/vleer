import SwiftUI
import VleerKit

struct SongDownloadStatus: View {
    @Environment(Engine.self) private var engine
    let songId: String

    var body: some View {
        if engine.pendingDownloads.contains(songId) {
            ProgressRing(progress: engine.currentDownload == songId ? engine.downloadRatio : 0, size: 16)
                .accessibilityLabel("Downloading")
        } else {
            SourceMarkerIcon(songId: songId)
        }
    }
}

struct SourceMarkerIcon: View {
    @Environment(Engine.self) private var engine
    let songId: String

    var body: some View {
        let _ = (engine.libraryVersion, engine.downloadsVersion)
        if let marker = engine.core.sourceMarker(kind: .song, id: songId) {
            DIcon(name: marker.icon, color: Theme.textSecondary, size: 16)
                .accessibilityLabel(marker.label)
        }
    }
}

struct ProgressRing: View {
    let progress: Double
    let size: CGFloat

    var body: some View {
        ZStack {
            Circle()
                .stroke(Theme.border, lineWidth: 2)
            Circle()
                .trim(from: 0, to: min(max(progress, 0.04), 1))
                .stroke(Theme.accent, style: StrokeStyle(lineWidth: 2, lineCap: .round))
                .rotationEffect(.degrees(-90))
                .animation(.smooth(duration: 0.25), value: progress)
        }
        .frame(width: size, height: size)
    }
}
