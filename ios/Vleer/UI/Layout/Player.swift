import SwiftUI
import VleerKit

private let titleGap: CGFloat = 24

struct PlayerView: View, Equatable {
    @Environment(Engine.self) private var engine
    @Binding var queueFloat: QueueFloat?
    let onClose: () -> Void
    @State private var coverSide: CGFloat = 0
    @State private var stageHeight: CGFloat = 0
    @State private var rowHeight: CGFloat = 52

    nonisolated static func == (lhs: PlayerView, rhs: PlayerView) -> Bool {
        true
    }

    private var fittedSide: CGFloat {
        guard stageHeight > 0 else { return coverSide }
        return max(min(coverSide, stageHeight - rowHeight - titleGap), 0)
    }

    private var panelOverhang: CGFloat {
        engine.player.failure == nil ? titleGap : 0
    }

    private var queueMode: Bool {
        engine.playerPanel != .cover
    }

    var body: some View {
        let player = engine.player
        PlayerColumn(rowHeight: rowHeight) {
            grabber
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { coverSide = $0 }

            ZStack(alignment: .topLeading) {
                Color.clear
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { stageHeight = $0 }
                    .onChange(of: fittedSide) { _, side in engine.playerCoverSide = side }

                panel(.queue) {
                    QueuePanel(floating: $queueFloat)
                }
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frame in
                    engine.panelFrame = frame
                }

                panel(.lyrics, gap: 0) {
                    LyricsPanel()
                }
                .padding(.horizontal, -Theme.playerMargin)

                movingRow
            }
            .mask(Rectangle().padding(.bottom, -panelOverhang).padding(.horizontal, -Theme.playerMargin))

            VStack(alignment: .leading, spacing: Theme.gapSmall) {
                if let failure = player.failure {
                    Text(failure)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.warning)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }

                PlayerProgress()
                    .allowsHitTesting(player.current != nil)

                AudioInfoLine(info: player.audioInfo)
            }

            controls
                .frame(maxWidth: .infinity)
                .padding(.vertical, -12)
                .allowsHitTesting(player.current != nil)

            volume
                .padding(.vertical, -6)

            HStack(spacing: 0) {
                panelButton(.lyrics, icon: "lyrics", label: "Lyrics")
                panelButton(.queue, icon: "queue", label: "Queue")
            }
        }
        .padding(.horizontal, Theme.playerMargin)
        .padding(.bottom, Theme.playerMargin)
        .padding(.top, Theme.gapSmall)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .disabled(engine.sheetDragging)
        .background(alignment: .bottom) {
            if engine.appearance.spectrum {
                SpectrumView()
                    .frame(height: 180)
                    .padding(.bottom, -Theme.playerMargin)
            }
        }
        .overlay(alignment: .topLeading) {
            SystemVolumeHost(volume: engine.volume)
                .frame(width: 1, height: 1)
                .offset(x: -200, y: -200)
                .allowsHitTesting(false)
        }
    }

    private func panel<Content: View>(_ kind: PlayerPanel, gap: CGFloat = Theme.gap, @ViewBuilder content: () -> Content) -> some View {
        let shown = engine.playerPanel == kind
        return content()
            .padding(.top, Theme.rowArt + gap)
            .padding(.bottom, -panelOverhang)
            .opacity(shown ? 1 : 0)
            .offset(y: shown ? 0 : 180)
            .allowsHitTesting(shown)
    }

    private func panelButton(_ kind: PlayerPanel, icon: String, label: String) -> some View {
        let active = engine.playerPanel == kind
        return Button {
            withAnimation(Theme.ease) { engine.playerPanel = active ? .cover : kind }
        } label: {
            DIcon(name: icon, color: active ? Theme.accent : Theme.textSecondary)
                .frame(maxWidth: .infinity)
                .contentShape(Rectangle().inset(by: -12))
        }
        .buttonStyle(SheetButtonStyle())
        .accessibilityLabel(label)
    }

    private func titleBlock(title: Font, subtitle: Font) -> some View {
        let player = engine.player
        let artist = player.current?.artist ?? "Artist"
        return MarqueeScope {
            VStack(alignment: .leading, spacing: 4) {
                MarqueeText(text: player.current?.title ?? "Not Playing", font: title, color: Theme.text)
                if !artist.isEmpty {
                    MarqueeText(text: artist, font: subtitle, color: Theme.textSecondary)
                }
            }
        }
    }

    private var movingRow: some View {
        let big = stageHeight > 0 ? stageHeight - rowHeight : coverSide + titleGap
        let shift = Theme.rowArt + Theme.gap
        return HStack(alignment: .center, spacing: Theme.gap) {
            titleMenu(title: Theme.sectionTitle, subtitle: Theme.body)
                .scaleEffect(queueMode ? 0.86 : 1, anchor: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, Theme.gapSmall)
            heart
            more
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowHeight = $0 }
        .padding(.leading, queueMode ? shift : 0)
        .frame(height: queueMode ? Theme.rowArt : nil)
        .offset(y: queueMode ? 0 : big)
    }

    private func titleMenu(title: Font, subtitle: Font) -> some View {
        let player = engine.player
        let song = player.current
        let artists = (song?.artist ?? "").components(separatedBy: ", ").filter { !$0.isEmpty }
        return Menu {
            if let song {
                ForEach(artists, id: \.self) { name in
                    Button {
                        engine.openArtist(name) { onClose() }
                    } label: {
                        MenuLabel("Go to \(name)", "artist")
                    }
                }
                if let albumId = song.albumId {
                    Button {
                        if let album = try? engine.core.albumInfo(albumId: albumId) {
                            engine.push(album)
                            onClose()
                        }
                    } label: {
                        MenuLabel("Go to Album", "album")
                    }
                }
            }
        } label: {
            titleBlock(title: title, subtitle: subtitle)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(SheetButtonStyle())
        .disabled(song == nil)
    }

    private var more: some View {
        let song = engine.player.current
        return Menu {
            if let song {
                engine.menuItems(.song(song), afterNavigate: { onClose() })
            }
        } label: {
            DIcon(name: "dots", color: Theme.textSecondary)
                .frame(width: 44, height: 44)
        }
        .menuStyle(.button)
        .buttonStyle(SheetButtonStyle())
        .padding(.trailing, -10)
        .allowsHitTesting(song != nil)
    }

    private var heart: some View {
        let player = engine.player
        return Button {
            player.toggleFavorite()
        } label: {
            DIcon(
                name: "favorite",
                color: player.isFavorite ? Theme.accent : Theme.textSecondary
            )
            .frame(width: 44, height: 44)
        }
        .buttonStyle(SheetButtonStyle())
        .allowsHitTesting(player.current != nil)
        .padding(.trailing, -10)
    }

    private var grabber: some View {
        Button {
            onClose()
        } label: {
            Capsule()
                .fill(Theme.textSecondary.opacity(0.8))
                .frame(width: 56, height: 4)
                .frame(maxWidth: .infinity)
                .frame(height: 24)
                .contentShape(Rectangle())
        }
        .buttonStyle(SheetButtonStyle())
    }

    private var controls: some View {
        let player = engine.player
        return HStack(spacing: Theme.section) {
            iconButton("previous") { player.previous() }
            Button {
                player.togglePlayPause()
            } label: {
                PlayPauseIcon(isPlaying: player.isPlaying, color: Theme.text, size: 40)
                    .frame(width: 64, height: 64)
                    .contentShape(Rectangle())
            }
            .buttonStyle(SheetButtonStyle())
            iconButton("next") { player.next() }
        }
    }

    private var volume: some View {
        let dragging = engine.sheetDragging
        return HStack(spacing: Theme.gap) {
            DIcon(name: "volume-1", color: Theme.textSecondary)
            DashedSlider(
                value: Binding(
                    get: { engine.volume.value },
                    set: { engine.volume.set($0) }
                ),
                cancelled: dragging
            )
            .frame(height: 32)
            DIcon(name: "volume-4", color: Theme.textSecondary)
        }
    }

    private func iconButton(_ icon: String, tint: Color = Theme.text, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            DIcon(name: icon, color: tint)
                .frame(width: Theme.controlHeight, height: Theme.controlHeight)
                .contentShape(Rectangle())
        }
        .buttonStyle(SheetButtonStyle())
    }
}

private struct PlayerColumn: Layout {
    let rowHeight: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let natural = ProposedViewSize(width: bounds.width, height: nil)
        let heights = subviews.indices.map { $0 == 1 ? bounds.width + titleGap + rowHeight : subviews[$0].sizeThatFits(natural).height }
        let free = bounds.height - heights.reduce(0, +) - Theme.gap - titleGap
        let count = CGFloat(subviews.count - 3)
        let gap = max(free / count, Theme.gapSmall)
        let deficit = max(Theme.gapSmall * count - free, 0)
        var y = bounds.minY
        for index in subviews.indices {
            let height = index == 1 ? max(heights[index] - deficit, rowHeight) : heights[index]
            subviews[index].place(
                at: CGPoint(x: bounds.minX, y: y),
                proposal: ProposedViewSize(width: bounds.width, height: height)
            )
            y += height + (index == 0 ? Theme.gap : index == 1 ? titleGap : gap)
        }
    }
}

struct PlayerProgress: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        let player = engine.player
        DesktopProgressBar(
            position: player.position,
            duration: player.duration,
            cancelled: engine.sheetDragging,
            onScrub: { player.scrub(to: $0) },
            onCommit: { player.seek(to: $0) },
            onCancel: { player.cancelScrub() }
        )
    }
}

struct AudioInfoLine: View {
    @Environment(Engine.self) private var engine
    let info: AudioInfo?

    var body: some View {
        HStack(spacing: 6) {
            if let info {
                let sources = engine.player.current.map { engine.badges(.song, $0.id) }
                if let sources {
                    SourceBadgeRow(sources: sources)
                }
                let details = describe(info, origin: sources?.badges.isEmpty ?? true)
                if !details.isEmpty {
                    Text(details)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .lineLimit(1)
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 18)
        .accessibilityElement(children: .combine)
    }

    private func describe(_ info: AudioInfo, origin: Bool) -> String {
        var parts: [String] = []
        if origin {
            switch info.origin {
            case .local: parts.append("Local file")
            case .downloaded: parts.append("Downloaded")
            case .streaming: parts.append("Streaming")
            }
        }
        if let format = info.format, !format.isEmpty {
            parts.append(format.uppercased())
        }
        if let quality = info.quality {
            parts.append(quality)
        }
        if info.transcoded {
            parts.append("transcoded")
        }
        return parts.joined(separator: " · ")
    }
}

struct SheetButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .opacity(configuration.isPressed ? 0.6 : 1)
    }
}
