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
                HStack(spacing: 0) {
                    cover
                        .zIndex(1)
                    MarqueeScope {
                        VStack(alignment: .leading, spacing: 0) {
                            MarqueeText(text: player.current?.title ?? "Not Playing", font: Theme.subtextStrong, color: Theme.text, bleed: textGap)
                            MarqueeText(text: player.current?.artist ?? "Artist", font: Theme.subtextRegular, color: Theme.text, bleed: textGap)
                        }
                    }
                    .padding(.leading, textGap)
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
                    .frame(width: inline ? 32 : 36, height: inline ? 40 : 32)
            }
            .buttonStyle(.plain)
            .allowsHitTesting(player.current != nil)
            if !inline {
                Button {
                    player.next()
                } label: {
                    DIcon(name: "next", color: Theme.text)
                        .frame(width: 36, height: 32)
                }
                .buttonStyle(.plain)
                .allowsHitTesting(player.current != nil)
            }
        }
        .padding(.leading, Theme.gap)
        .padding(.trailing, inline ? Theme.gapSmall : Theme.gap)
        .padding(.vertical, inline ? 0 : Theme.gapSmall)
    }

    private var textGap: CGFloat {
        inline ? 8 : 12
    }

    @ViewBuilder
    private var cover: some View {
        let side: CGFloat = inline ? 28 : 32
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
