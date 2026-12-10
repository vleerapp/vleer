import SwiftUI
import VleerKit

struct MiniPlayer: View {
    @Environment(Engine.self) private var engine
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement

    var body: some View {
        MiniPlayerContent(inline: placement == .inline, replica: false)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .onGeometryChange(for: CGRect.self) { proxy in
                proxy.frame(in: .global)
            } action: { frame in
                if !engine.playerMounted {
                    engine.miniBarFrame = frame
                    engine.miniInline = placement == .inline
                }
            }
    }
}

struct MiniPlayerContent: View {
    @Environment(Engine.self) private var engine
    let inline: Bool
    let replica: Bool

    var body: some View {
        let player = engine.player
        HStack(spacing: 0) {
            Button {
                engine.openPlayer()
            } label: {
                HStack(spacing: inline ? 8 : 12) {
                    cover
                    VStack(alignment: .leading, spacing: 0) {
                        Text(player.current?.title ?? "Not Playing")
                            .font(Theme.itemTitle)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                            .minimumScaleFactor(inline ? 0.7 : 0.85)
                        Text(player.current?.artist ?? "Artist")
                            .font(Theme.itemCaption)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                            .minimumScaleFactor(inline ? 0.7 : 0.85)
                    }
                    Spacer(minLength: Theme.gapSmall)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Now Playing")
            Button {
                player.togglePlayPause()
            } label: {
                PlayPauseIcon(isPlaying: player.isPlaying, color: Theme.text)
                    .frame(width: inline ? 32 : 36, height: 40)
            }
            .buttonStyle(.plain)
            .allowsHitTesting(player.current != nil)
            if !inline {
                Button {
                    player.next()
                } label: {
                    DIcon(name: "next", color: Theme.text)
                        .frame(width: 36, height: 40)
                }
                .buttonStyle(.plain)
                .allowsHitTesting(player.current != nil)
            }
        }
        .padding(.leading, Theme.gap)
        .padding(.trailing, inline ? Theme.gapSmall : Theme.gap)
    }

    @ViewBuilder
    private var cover: some View {
        let side: CGFloat = inline ? 28 : 36
        if replica {
            Color.clear.frame(width: side, height: side)
        } else {
            CoverView(imageId: engine.player.current?.imageId, size: side)
                .onGeometryChange(for: CGRect.self) { proxy in
                    proxy.frame(in: .global)
                } action: { frame in
                    if !engine.playerMounted {
                        engine.miniCoverFrame = frame
                    }
                }
        }
    }
}
