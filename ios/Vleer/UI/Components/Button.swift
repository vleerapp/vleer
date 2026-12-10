import SwiftUI

enum DesktopButtonVariant {
    case standard
    case accent
    case destructive
}

struct DesktopButton: View {
    let title: String
    var icon: String?
    var variant: DesktopButtonVariant = .standard
    var height: CGFloat = Theme.buttonLabel
    let action: () -> Void

    var body: some View {
        switch variant {
        case .accent:
            Button(action: action) { label(color: Theme.background) }
                .buttonStyle(.glassProminent)
                .tint(Theme.accent)
                .buttonBorderShape(.capsule)
                .controlSize(.regular)
        case .standard, .destructive:
            Button(action: action) { label(color: variant == .destructive ? Theme.destructive : Theme.text) }
                .buttonStyle(.glass)
                .buttonBorderShape(.capsule)
                .controlSize(.regular)
        }
    }

    private func label(color: Color) -> some View {
        HStack(spacing: Theme.gapSmall) {
            if let icon {
                DIcon(name: icon, color: color)
            }
            Text(title)
                .font(Theme.bodyMedium)
                .foregroundStyle(color)
        }
        .frame(maxWidth: .infinity, minHeight: height)
    }
}

struct LibraryPlayShuffleBar: View {
    let onPlay: () -> Void
    let onShuffle: () -> Void

    var body: some View {
        GlassEffectContainer(spacing: Theme.gap) {
            HStack(spacing: Theme.gap) {
                DesktopButton(title: "Play", icon: "play", variant: .accent, height: Theme.controlLabel, action: onPlay)
                DesktopButton(title: "Shuffle", icon: "shuffle", height: Theme.controlLabel, action: onShuffle)
            }
        }
    }
}

struct PlayShuffleBar: View {
    let onPlay: () -> Void
    let onShuffle: () -> Void
    var downloadSongIds: [String] = []

    private let height = Theme.controlLabel

    var body: some View {
        GlassEffectContainer(spacing: Theme.gap) {
            Button(action: onPlay) {
                HStack(spacing: Theme.gapSmall) {
                    DIcon(name: "play", color: Theme.background)
                    Text("Play")
                        .font(Theme.bodyMedium)
                        .foregroundStyle(Theme.background)
                }
                .frame(width: 160, height: height)
            }
            .buttonStyle(.glassProminent)
            .tint(Theme.accent)
            .buttonBorderShape(.capsule)
            .overlay(alignment: .leading) {
                Button(action: onShuffle) {
                    DIcon(name: "shuffle", color: Theme.text)
                        .frame(width: height, height: height)
                }
                .buttonStyle(.glass)
                .buttonBorderShape(.circle)
                .alignmentGuide(.leading) { dimensions in
                    dimensions.width + Theme.gap
                }
            }
            .overlay(alignment: .trailing) {
                DownloadButton(songIds: downloadSongIds, size: height)
                    .alignmentGuide(.trailing) { _ in -Theme.gap }
            }
            .frame(maxWidth: .infinity)
        }
    }
}
