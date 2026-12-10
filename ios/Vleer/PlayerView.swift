import SwiftUI
import VleerKit

private struct MiniReplica: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        let player = engine.player
        HStack(spacing: 0) {
            HStack(spacing: 12) {
                Color.clear.frame(width: 36, height: 36)
                VStack(alignment: .leading, spacing: 0) {
                    Text(player.current?.title ?? "Not Playing")
                        .font(Theme.itemTitle)
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                    Text(player.current?.artist ?? "Artist")
                        .font(Theme.itemCaption)
                        .foregroundStyle(Theme.text)
                        .lineLimit(1)
                }
                Spacer(minLength: Theme.gapSmall)
            }
            PlayPauseIcon(isPlaying: player.isPlaying, color: Theme.text)
                .frame(width: 36, height: 40)
            DIcon(name: "next", color: Theme.text)
                .frame(width: 36, height: 40)
        }
        .padding(.horizontal, Theme.gap)
    }
}

struct PlayerOverlay: View {
    @Environment(Engine.self) private var engine
    @State private var progress: CGFloat = 0
    @State private var drag: CGFloat = 0
    @State private var closing = false
    @State private var queueFloat: QueueFloat?

    private let openSpring = Animation.spring(response: 0.46, dampingFraction: 0.88)
    private let closeSpring = Animation.spring(response: 0.4, dampingFraction: 0.92)
    private let openRadius: CGFloat = 55

    private static var safeInsets: UIEdgeInsets {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first?.keyWindow?.safeAreaInsets ?? UIEdgeInsets(top: 59, left: 0, bottom: 34, right: 0)
    }

    private func lerp(_ from: CGFloat, _ to: CGFloat, _ t: CGFloat) -> CGFloat {
        from + (to - from) * t
    }

    private func ramp(_ value: CGFloat, from: CGFloat, to: CGFloat) -> CGFloat {
        max(0, min(1, (value - from) / (to - from)))
    }

    var body: some View {
        let insets = Self.safeInsets
        let p = max(0, min(1, progress))
        GeometryReader { proxy in
            let size = proxy.size
            let bar = engine.miniBarFrame == .zero
                ? CGRect(x: Theme.margin, y: size.height - 150, width: size.width - Theme.margin * 2, height: 48)
                : engine.miniBarFrame
            let miniCover = engine.miniCoverFrame == .zero
                ? CGRect(x: bar.minX + Theme.gap, y: bar.minY + (bar.height - 36) / 2, width: 36, height: 36)
                : engine.miniCoverFrame
            let rect = CGRect(
                x: lerp(bar.minX, 0, p),
                y: lerp(bar.minY, drag, p),
                width: lerp(bar.width, size.width, p),
                height: lerp(bar.height, size.height + openRadius * 2, p)
            )
            let radius = lerp(bar.height / 2, openRadius, p)
            let bottomRadius = radius
            let shape = UnevenRoundedRectangle(topLeadingRadius: radius, bottomLeadingRadius: bottomRadius, bottomTrailingRadius: bottomRadius, topTrailingRadius: radius, style: .continuous)
            let solid = ramp(p, from: 0, to: 0.12)
            let mini = 1 - ramp(p, from: 0, to: 0.16)
            let content = ramp(p, from: 0.3, to: 0.75)
            let coverTop = insets.top + Theme.gapSmall + 24 + Theme.playerMargin
            let big = size.width - Theme.playerMargin * 2
            let target = engine.playerQueueMode
                ? CGRect(x: Theme.playerMargin, y: coverTop, width: Theme.rowArt, height: Theme.rowArt)
                : CGRect(x: Theme.playerMargin, y: coverTop, width: big, height: big)
            let cover = CGRect(
                x: lerp(miniCover.minX, target.minX, p),
                y: rect.minY + lerp(miniCover.minY - bar.minY, target.minY, p),
                width: lerp(miniCover.width, target.width, p),
                height: lerp(miniCover.height, target.height, p)
            )
            ZStack(alignment: .topLeading) {
                ZStack(alignment: .topLeading) {
                    Theme.background.opacity(solid)
                    Color.clear
                        .glassEffect(.regular, in: shape)
                        .opacity(1 - solid)
                    MiniReplica()
                        .frame(width: bar.width, height: bar.height)
                        .opacity(mini)
                    PlayerView(
                        queueMode: Binding(get: { engine.playerQueueMode }, set: { engine.playerQueueMode = $0 }),
                        queueFloat: $queueFloat,
                        reveal: 1,
                        onClose: shrinkAway
                    )
                        .padding(.top, insets.top)
                        .padding(.bottom, insets.bottom)
                        .frame(width: size.width, height: size.height)
                        .coordinateSpace(name: "sheet")
                        .scaleEffect(rect.width / size.width, anchor: .topLeading)
                        .opacity(content)
                        .allowsHitTesting(p > 0.9)
                    if let queueFloat {
                        FloatingQueueRow(
                            floating: queueFloat,
                            bounds: CGRect(x: 0, y: insets.top, width: size.width, height: size.height - insets.top - insets.bottom)
                        )
                    }
                }
                .frame(width: rect.width, height: rect.height, alignment: .topLeading)
                .clipShape(shape)
                .overlay {
                    shape
                        .strokeBorder(Theme.border.opacity(0.35), lineWidth: 1)
                        .opacity((p < 0.98 || drag > 0) ? 1 : 0)
                        .allowsHitTesting(false)
                }
                .offset(x: rect.minX, y: rect.minY)

                CoverView(imageId: engine.player.current?.imageId, size: nil)
                    .frame(width: max(cover.width, 1), height: max(cover.height, 1))
                    .scaleEffect((engine.player.isPlaying || engine.playerQueueMode) ? 1 : 1 - 0.14 * p)
                    .animation(.bouncy(duration: 0.55, extraBounce: 0.25), value: engine.player.isPlaying)
                    .offset(x: cover.minX, y: cover.minY)
                    .allowsHitTesting(false)
            }
            .gesture(sheetDrag, including: engine.playerQueueMode ? .subviews : .all)
            .overlay(alignment: .top) {
                if engine.playerQueueMode {
                    Color.clear
                        .frame(height: insets.top + 36)
                        .contentShape(Rectangle())
                        .gesture(sheetDrag)
                }
            }
        }
        .opacity(closing ? min(1, p / 0.2) : 1)
        .onChange(of: progress) { _, value in
            if closing && value < 0.25 && engine.accessoryHidden {
                engine.accessoryHidden = false
            }
        }
        .ignoresSafeArea()
        .onAppear {
            DispatchQueue.main.async {
                withAnimation(openSpring) { progress = 1 }
            }
        }
    }

    private var sheetDrag: some Gesture {
        DragGesture(minimumDistance: 12)
            .onChanged { value in
                guard progress >= 0.98 else { return }
                drag = max(0, value.translation.height)
            }
            .onEnded { value in
                guard progress >= 0.98 else { return }
                if value.translation.height > 120 || value.predictedEndTranslation.height > 360 {
                    shrinkAway()
                } else {
                    withAnimation(openSpring) { drag = 0 }
                }
            }
    }

    private func shrinkAway() {
        closing = true
        withAnimation(closeSpring, completionCriteria: .logicallyComplete) {
            progress = 0
        } completion: {
            engine.accessoryHidden = false
            engine.playerMounted = false
        }
    }
}

struct PlayerView: View {
    @Environment(Engine.self) private var engine
    @Binding var queueMode: Bool
    @Binding var queueFloat: QueueFloat?
    var reveal: CGFloat = 1
    let onClose: () -> Void
    @State private var bigFrame = CGRect.zero
    @State private var topHeight: CGFloat?
    @State private var rowHeight: CGFloat = 52

    var body: some View {
        let player = engine.player
        VStack(alignment: .leading, spacing: 0) {
            grabber
                .stage(reveal, 0.3, 0.6)

            ZStack(alignment: .topLeading) {
                VStack(alignment: .leading, spacing: 0) {
                    Color.clear
                        .aspectRatio(1, contentMode: .fit)
                        .frame(maxWidth: .infinity)
                        .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                            bigFrame = CGRect(origin: .zero, size: size)
                        }
                    Color.clear
                        .frame(height: rowHeight)
                        .padding(.top, Theme.playerMargin)
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    topHeight = height
                }

                QueuePanel(floating: $queueFloat)
                    .padding(.top, Theme.rowArt + Theme.gap)
                    .padding(.bottom, -Theme.playerMargin)
                    .opacity(queueMode ? 1 : 0)
                    .offset(y: queueMode ? 0 : 180)
                    .allowsHitTesting(queueMode)

                movingRow
            }
            .frame(height: topHeight, alignment: .top)
            .mask(Rectangle().padding(.bottom, -Theme.playerMargin))
            .stage(reveal, 0.35, 0.7)
            .padding(.top, Theme.playerMargin)

            if let failure = player.failure {
                Text(failure)
                    .font(Theme.caption)
                    .foregroundStyle(Theme.warning)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.top, Theme.gapSmall)
            }

            PlayerProgress()
                .stage(reveal, 0.45, 0.78)
                .padding(.top, Theme.playerMargin)
                .allowsHitTesting(player.current != nil)

            Spacer(minLength: Theme.gap)

            controls
                .stage(reveal, 0.5, 0.85)
                .frame(maxWidth: .infinity)
                .allowsHitTesting(player.current != nil)

            Spacer(minLength: Theme.gap)

            volume
                .stage(reveal, 0.55, 0.9)

            Button {
                withAnimation(Theme.ease) { queueMode.toggle() }
            } label: {
                DIcon(name: "queue", color: queueMode ? Theme.accent : Theme.textSecondary)
                    .frame(maxWidth: .infinity)
                    .contentShape(Rectangle().inset(by: -12))
            }
            .buttonStyle(.plain)
            .stage(reveal, 0.6, 0.95)
            .padding(.top, Theme.gap)
        }
        .padding(.horizontal, Theme.playerMargin)
        .padding(.bottom, Theme.playerMargin)
        .padding(.top, Theme.gapSmall)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .overlay(alignment: .topLeading) {
            SystemVolumeHost(volume: engine.volume)
                .frame(width: 1, height: 1)
                .offset(x: -200, y: -200)
                .allowsHitTesting(false)
        }
    }

    private func titleBlock(title: Font, subtitle: Font) -> some View {
        let player = engine.player
        return VStack(alignment: .leading, spacing: 4) {
            Text(player.current?.title ?? "Not Playing")
                .font(title)
                .foregroundStyle(Theme.text)
                .lineLimit(1)
            Text(player.current?.artist ?? "Artist")
                .font(subtitle)
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(1)
        }
    }

    private var movingRow: some View {
        let big = bigFrame.height + Theme.playerMargin
        let shift = Theme.rowArt + Theme.gap
        return HStack(alignment: .center, spacing: Theme.gap) {
            titleMenu(title: Theme.playerTitle, subtitle: Theme.playerSubtitle)
                .scaleEffect(queueMode ? 0.86 : 1, anchor: .leading)
            Spacer(minLength: Theme.gapSmall)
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
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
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
        .buttonStyle(.plain)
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
        .buttonStyle(.plain)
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
            .buttonStyle(.plain)
            iconButton("next") { player.next() }
        }
    }

    private var volume: some View {
        HStack(spacing: Theme.gap) {
            DIcon(name: "volume-1", color: Theme.textSecondary)
            DashedSlider(
                value: Binding(
                    get: { engine.volume.value },
                    set: { engine.volume.set($0) }
                )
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
        .buttonStyle(.plain)
    }
}

struct PlayerProgress: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        let player = engine.player
        DesktopProgressBar(
            position: player.position,
            duration: player.duration,
            onScrub: { player.scrub(to: $0) },
            onCommit: { player.seek(to: $0) }
        )
    }
}

private struct RevealStage: ViewModifier {
    let reveal: CGFloat
    let from: CGFloat
    let to: CGFloat

    func body(content: Content) -> some View {
        let t = max(0, min(1, (reveal - from) / (to - from)))
        content
            .opacity(t)
            .offset(y: (1 - t) * 28)
    }
}

private extension View {
    func stage(_ reveal: CGFloat, _ from: CGFloat, _ to: CGFloat) -> some View {
        modifier(RevealStage(reveal: reveal, from: from, to: to))
    }
}
