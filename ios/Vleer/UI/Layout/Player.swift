import SwiftUI
import VleerKit

struct PlayerView: View, Equatable {
    @Environment(Engine.self) private var engine
    @Binding var queueFloat: QueueFloat?
    let onClose: () -> Void
    @State private var coverSide: CGFloat = 0
    @State private var topHeight: CGFloat?
    @State private var rowHeight: CGFloat = 52

    nonisolated static func == (lhs: PlayerView, rhs: PlayerView) -> Bool {
        true
    }

    private var panelOverhang: CGFloat {
        engine.player.failure == nil ? Theme.playerMargin : 0
    }

    private var queueMode: Bool {
        engine.playerPanel != .cover
    }

    var body: some View {
        let player = engine.player
        VStack(alignment: .leading, spacing: 0) {
            grabber
                .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { coverSide = $0 }

            ZStack(alignment: .topLeading) {
                VStack(alignment: .leading, spacing: 0) {
                    Color.clear
                        .frame(height: coverSide)
                        .frame(maxWidth: .infinity)
                    Color.clear
                        .frame(height: rowHeight)
                        .padding(.top, Theme.playerMargin)
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    topHeight = height
                }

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
            .frame(height: topHeight, alignment: .top)
            .mask(Rectangle().padding(.bottom, -panelOverhang).padding(.horizontal, -Theme.playerMargin))
            .padding(.top, Theme.playerMargin)

            if let failure = player.failure {
                Text(failure)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.warning)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.top, Theme.gapSmall)
            }

            PlayerProgress()
                .padding(.top, Theme.playerMargin)
                .allowsHitTesting(player.current != nil)

            AudioInfoLine(info: player.audioInfo)
                .padding(.top, Theme.gapSmall)

            Spacer(minLength: Theme.gapSmall)

            controls
                .frame(maxWidth: .infinity)
                .padding(.vertical, -12)
                .allowsHitTesting(player.current != nil)

            Spacer(minLength: Theme.gapSmall)

            volume
                .padding(.vertical, -6)

            Spacer(minLength: Theme.gapSmall)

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
        let big = coverSide + Theme.playerMargin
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
                        if let artist = engine.core.artistByName(name: name) {
                            engine.push(artist)
                            onClose()
                        }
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
                MenuItems(target: .song(song), afterNavigate: { onClose() })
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
    let info: AudioInfo?

    var body: some View {
        HStack(spacing: 6) {
            if let info {
                DIcon(name: icon(info.origin), color: Theme.textSecondary, size: 14)
                Text(describe(info))
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
        }
        .frame(maxWidth: .infinity, minHeight: 18)
        .accessibilityElement(children: .combine)
    }

    private func icon(_ origin: AudioOrigin) -> String {
        switch origin {
        case .local: "local"
        case .downloaded: "downloaded"
        case .streaming: "remote"
        }
    }

    private func describe(_ info: AudioInfo) -> String {
        var parts: [String] = []
        switch info.origin {
        case .local: parts.append("Local file")
        case .downloaded: parts.append("Downloaded")
        case .streaming: parts.append("Streaming")
        }
        if let format = info.format, !format.isEmpty {
            parts.append(format.uppercased())
        }
        if let bitrate = info.bitrate, bitrate > 0 {
            parts.append("\(bitrate) kbps")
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
