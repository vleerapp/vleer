import SwiftUI
import VleerKit

struct PlayerOverlay: View {
    @Environment(Engine.self) private var engine
    @State private var clock: CGFloat = 0
    @State private var panelAmount: CGFloat = 0
    @State private var drag: CGFloat = 0
    @State private var fling: CGFloat = 0
    @State private var closing = false
    @State private var settled = false
    @State private var landed = false
    @State private var faded = false
    @State private var queueFloat: QueueFloat?
    @State private var dragArmed: Bool?
    @State private var startP: CGFloat = 0
    @State private var resume: SheetMetrics?
    @State private var lift: CGFloat = 0
    @State private var closeEpoch = 0
    @State private var probe = SheetProbe()
    @GestureState private var touching = false

    private let dragSpring = Animation.spring(response: 0.36, dampingFraction: 1)

    private static var safeInsets: UIEdgeInsets {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .first?.keyWindow?.safeAreaInsets ?? UIEdgeInsets(top: 59, left: 0, bottom: 34, right: 0)
    }

    var body: some View {
        let insets = Self.safeInsets
        GeometryReader { proxy in
            let size = proxy.size
            let bar = engine.miniBarFrame == .zero
                ? CGRect(x: Theme.margin, y: size.height - 150, width: size.width - Theme.margin * 2, height: 48)
                : engine.miniBarFrame
            let miniCover = engine.miniCoverFrame == .zero
                ? CGRect(x: bar.minX + Theme.gap, y: bar.minY + (bar.height - 36) / 2, width: 36, height: 36)
                : engine.miniCoverFrame
            PlayerSheet(
                clock: clock,
                panelAmount: panelAmount,
                closing: closing,
                settled: settled,
                landed: landed,
                drag: drag,
                fling: fling,
                size: size,
                insets: insets,
                bar: bar,
                miniCover: miniCover,
                startP: startP,
                resume: resume,
                lift: lift,
                probe: probe,
                queueFloat: $queueFloat,
                onClose: { shrinkAway(velocity: 0) },
                onTap: reopen
            )
            .simultaneousGesture(sheetDrag(barTop: bar.minY))
            .onChange(of: touching) { _, value in
                if !value {
                    releaseDrag()
                }
            }
        }
        .opacity(faded ? 0 : 1)
        .allowsHitTesting(!faded)
        .ignoresSafeArea()
        .onChange(of: engine.playerPanel) { _, panel in
            withAnimation(Theme.ease) {
                panelAmount = panel == .cover ? 0 : 1
            }
        }
        .onAppear {
            panelAmount = engine.playerPanel == .cover ? 0 : 1
            DispatchQueue.main.async {
                withAnimation(.linear(duration: SheetSpring.openDuration), completionCriteria: .logicallyComplete) {
                    clock = 1
                } completion: {
                    settled = !closing
                }
            }
        }
    }

    private func sheetDrag(barTop: CGFloat) -> some Gesture {
        DragGesture(minimumDistance: 12, coordinateSpace: .global)
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                guard settled else {
                    dragArmed = false
                    return
                }
                if dragArmed == nil {
                    dragArmed = canDrag(from: value.startLocation, translation: value.translation)
                }
                guard dragArmed == true else { return }
                if !engine.sheetDragging {
                    engine.sheetDragging = true
                }
                drag = max(0, value.translation.height)
            }
            .onEnded { value in
                let armed = dragArmed == true
                dragArmed = nil
                releaseSheet()
                guard settled, armed else { return }
                if value.translation.height > 120 || value.predictedEndTranslation.height > 360 {
                    shrinkAway(velocity: value.velocity.height / max(1, barTop - drag))
                } else {
                    withAnimation(dragSpring) { drag = 0 }
                }
            }
    }

    private func canDrag(from start: CGPoint, translation: CGSize) -> Bool {
        guard translation.height > abs(translation.width) else { return false }
        let panel = engine.playerPanel
        let header = Theme.rowArt + (panel == .queue ? Theme.gap : 0)
        guard panel != .cover, engine.panelFrame.contains(start), start.y >= engine.panelFrame.minY + header else { return true }
        if panel == .queue {
            return engine.queueAtTop && start.x < engine.panelFrame.maxX - 52
        }
        return engine.lyricsAtTop
    }

    private func releaseDrag() {
        Task {
            guard dragArmed != nil else { return }
            dragArmed = nil
            releaseSheet()
            if !closing {
                withAnimation(dragSpring) { drag = 0 }
            }
        }
    }

    private func releaseSheet() {
        DispatchQueue.main.async {
            engine.sheetDragging = false
        }
    }

    private func shrinkAway(velocity: CGFloat) {
        guard !closing else { return }
        resume = nil
        startP = 0
        fling = max(0, min(10, velocity))
        closing = true
        settled = false
        closeEpoch += 1
        let token = closeEpoch
        withAnimation(.linear(duration: SheetSpring.closeDuration), completionCriteria: .logicallyComplete) {
            clock = 0
        } completion: {
            guard token == closeEpoch else { return }
            handOver(token)
        }
    }

    private func reopen() {
        guard closing else { return }
        let snapshot = PlayerSheet.metrics(clock: probe.clock, closing: true, startP: 0, fling: fling, lift: nil)
        closeEpoch += 1
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            if landed {
                engine.accessoryHidden = true
            }
            landed = false
            faded = false
            lift = 0
            resume = snapshot
            startP = snapshot.p
            closing = false
            settled = false
            drag = 0
        }
        withAnimation(.linear(duration: SheetSpring.openDuration), completionCriteria: .logicallyComplete) {
            lift = 1
        } completion: {
            var finish = Transaction()
            finish.disablesAnimations = true
            withTransaction(finish) {
                clock = 1
                resume = nil
                startP = 0
                lift = 0
            }
            settled = !closing
        }
    }

    private func handOver(_ token: Int) {
        let session = engine.playerSession
        landed = true
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            engine.accessoryHidden = false
        }
        Task {
            try? await Task.sleep(for: .milliseconds(220))
            guard session == engine.playerSession, token == closeEpoch else { return }
            withAnimation(.easeOut(duration: 0.1)) {
                faded = true
            }
            try? await Task.sleep(for: .milliseconds(100))
            guard session == engine.playerSession, token == closeEpoch else { return }
            engine.playerMounted = false
        }
    }
}

private struct SheetSpring {
    let response: CGFloat
    let damping: CGFloat

    static let size = SheetSpring(response: 0.36, damping: 1)
    static let top = SheetSpring(response: 0.35, damping: 0.82)
    static let cover = SheetSpring(response: 0.4, damping: 0.67)
    static let openDuration = 0.5
    static let closeDuration = 0.65

    func progress(_ time: CGFloat, velocity: CGFloat = 0) -> CGFloat {
        let omega = 2 * CGFloat.pi / response
        guard damping < 1 else {
            return 1 - (1 + (omega - velocity) * time) * exp(-omega * time)
        }
        let damped = omega * sqrt(1 - damping * damping)
        let sine = (damping * omega - velocity) / damped
        return 1 - exp(-damping * omega * time) * (cos(damped * time) + sine * sin(damped * time))
    }
}

final class SheetProbe {
    var clock: CGFloat = 0
}

struct SheetMetrics {
    var p: CGFloat
    var rise: CGFloat
    var dip: CGFloat
    var solid: CGFloat
    var content: CGFloat
    var compact: CGFloat
    var blur: CGFloat
}

private struct PlayerSheet: View, Animatable {
    @Environment(Engine.self) private var engine
    var clock: CGFloat
    var panelAmount: CGFloat
    let closing: Bool
    let settled: Bool
    let landed: Bool
    let drag: CGFloat
    let fling: CGFloat
    let size: CGSize
    let insets: UIEdgeInsets
    let bar: CGRect
    let miniCover: CGRect
    let startP: CGFloat
    let resume: SheetMetrics?
    var lift: CGFloat
    let probe: SheetProbe
    @Binding var queueFloat: QueueFloat?
    let onClose: () -> Void
    let onTap: () -> Void

    private let openRadius: CGFloat = 55

    var animatableData: AnimatablePair<AnimatablePair<CGFloat, CGFloat>, CGFloat> {
        get { AnimatablePair(AnimatablePair(clock, panelAmount), lift) }
        set {
            clock = newValue.first.first
            panelAmount = newValue.first.second
            lift = newValue.second
        }
    }

    private func lerp(_ from: CGFloat, _ to: CGFloat, _ t: CGFloat) -> CGFloat {
        from + (to - from) * t
    }

    private func ramp(_ value: CGFloat, from: CGFloat, to: CGFloat) -> CGFloat {
        max(0, min(1, (value - from) / (to - from)))
    }

    static func phase(clock: CGFloat, closing: Bool, startP: CGFloat, lift: CGFloat?) -> CGFloat {
        let duration = closing ? SheetSpring.closeDuration : SheetSpring.openDuration
        let unit = closing ? 1 - clock : (lift ?? clock)
        let travel = SheetSpring.size.progress(max(0, unit) * CGFloat(duration))
        let ended = closing ? clock <= 0 : (lift ?? clock) >= 1
        return closing ? (ended ? 0 : 1 - travel) : (ended ? 1 : startP + (1 - startP) * travel)
    }

    static func metrics(clock: CGFloat, closing: Bool, startP: CGFloat, fling: CGFloat, lift: CGFloat?) -> SheetMetrics {
        let duration = closing ? SheetSpring.closeDuration : SheetSpring.openDuration
        let unit = closing ? 1 - clock : (lift ?? clock)
        let elapsed = max(0, unit) * CGFloat(duration)
        let ended = closing ? clock <= 0 : (lift ?? clock) >= 1
        let p = phase(clock: clock, closing: closing, startP: startP, lift: lift)
        let ramp = { (value: CGFloat, from: CGFloat, to: CGFloat) -> CGFloat in
            max(0, min(1, (value - from) / (to - from)))
        }
        return SheetMetrics(
            p: p,
            rise: closing ? (ended ? 0 : 1 - SheetSpring.top.progress(elapsed, velocity: fling)) : p,
            dip: closing ? (ended ? 0 : 1 - SheetSpring.cover.progress(elapsed, velocity: fling)) : p,
            solid: closing ? ramp(p, 0.5, 0.95) : ramp(p, 0.4, 0.95),
            content: closing ? ramp(p, 0.85, 1) : ramp(p, 0.3, 0.8),
            compact: 1 - (closing ? ramp(p, 0.88, 1) : ramp(p, 0.1, 0.8)),
            blur: closing ? 3 * max(0, 1 - abs(p - 0.6) / 0.4) : 0
        )
    }

    private func adjusted(_ metrics: SheetMetrics, resume: SheetMetrics) -> SheetMetrics {
        let origin = Self.metrics(clock: 0, closing: false, startP: startP, fling: 0, lift: 0)
        let weight = startP < 1 ? max(0, min(1, (1 - metrics.p) / (1 - startP))) : 0
        var result = metrics
        result.rise += (resume.rise - origin.rise) * weight
        result.dip += (resume.dip - origin.dip) * weight
        result.solid += (resume.solid - origin.solid) * weight
        result.content += (resume.content - origin.content) * weight
        result.compact += (resume.compact - origin.compact) * weight
        result.blur += (resume.blur - origin.blur) * weight
        return result
    }

    private var bigSide: CGFloat {
        engine.playerCoverSide > 0 ? engine.playerCoverSide : size.width - Theme.playerMargin * 2
    }

    private func coverTop(_ insets: UIEdgeInsets) -> CGFloat {
        insets.top + Theme.gapSmall + 24 + Theme.gap
    }

    private func coverPosition(_ metrics: SheetMetrics, closing: Bool, side: CGFloat, targetSide: CGFloat) -> CGFloat {
        let top = coverTop(insets)
        let minY = lerp(bar.minY, drag, metrics.rise)
        if closing {
            return lerp(miniCover.midY, drag + top + targetSide / 2, metrics.dip) - side / 2
        }
        return minY + lerp(miniCover.minY - bar.minY, top, metrics.p)
    }

    private func resolved() -> (SheetMetrics, CGFloat) {
        if closing {
            probe.clock = clock
        }
        var m = Self.metrics(clock: clock, closing: closing, startP: startP, fling: fling, lift: resume == nil ? nil : lift)
        guard !closing, let resume else { return (m, 0) }
        let targetSide = lerp(bigSide, Theme.rowArt, panelAmount)
        m = adjusted(m, resume: resume)
        let weight = startP < 1 ? max(0, min(1, (1 - m.p) / (1 - startP))) : 0
        let start = adjusted(Self.metrics(clock: 0, closing: false, startP: startP, fling: 0, lift: 0), resume: resume)
        let startSide = lerp(miniCover.width, targetSide, start.p)
        let from = coverPosition(resume, closing: true, side: startSide, targetSide: targetSide)
        let to = coverPosition(start, closing: false, side: startSide, targetSide: targetSide)
        return (m, (from - to) * weight)
    }

    var body: some View {
        let (m, coverShift) = resolved()
        let big = bigSide
        let targetSide = lerp(big, Theme.rowArt, panelAmount)
        let p = m.p
        let rise = m.rise
        let solid = m.solid
        let content = m.content
        let compact = m.compact
        let blur = m.blur
        let rect = CGRect(
            x: lerp(bar.minX, 0, p),
            y: lerp(bar.minY, drag, rise),
            width: lerp(bar.width, size.width, p),
            height: lerp(bar.height, size.height, p)
        )
        let radius = lerp(bar.height / 2, openRadius, p)
        let bottomRadius = radius * (1 - ramp(p, from: 0.9, to: 1))
        let shape = UnevenRoundedRectangle(
            topLeadingRadius: radius,
            bottomLeadingRadius: bottomRadius,
            bottomTrailingRadius: bottomRadius,
            topTrailingRadius: radius,
            style: p < 0.15 ? .circular : .continuous
        )
        let side = lerp(miniCover.width, targetSide, p)
        let targetX = lerp((size.width - big) / 2, Theme.playerMargin, panelAmount)
        let coverX = lerp(miniCover.minX, targetX, p)
        let coverY = coverPosition(m, closing: closing, side: side, targetSide: targetSide) + coverShift
        let resting = engine.player.isPlaying || engine.playerPanel != .cover
        let shrink = resting ? 0 : 0.14 * p
        let coverSide = max(side * (1 - shrink), 1)
        let inset = (side - coverSide) / 2

        ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                Theme.background.opacity(solid)
                MiniPlayerContent(inline: engine.miniInline, replica: true)
                    .frame(width: closing ? bar.width : rect.width, height: bar.height)
                    .opacity(compact)
                    .allowsHitTesting(false)
                PlayerView(queueFloat: $queueFloat, onClose: onClose)
                    .equatable()
                    .padding(.top, insets.top)
                    .padding(.bottom, insets.bottom)
                    .frame(width: size.width, height: size.height)
                    .coordinateSpace(name: "sheet")
                    .opacity(content)
                    .allowsHitTesting(settled)
            }
            .frame(width: rect.width, height: rect.height, alignment: .topLeading)
            .clipShape(shape)
            .contentShape(shape)
            .onTapGesture {
                if closing { onTap() }
            }
            .background {
                if p < 0.97 && !landed {
                    Color.clear
                        .glassEffect(.regular, in: shape)
                        .glassEffectTransition(.identity)
                }
            }
            .overlay {
                shape
                    .strokeBorder(Theme.border.opacity(0.35), lineWidth: 1)
                    .opacity((p < 0.98 || drag > 0) ? solid : 0)
                    .allowsHitTesting(false)
            }
            .offset(x: rect.minX, y: rect.minY)

            CoverView(imageId: engine.player.current?.imageId, size: coverSide)
                .blur(radius: blur)
                .offset(x: coverX + inset, y: coverY + inset)
                .animation(.bouncy(duration: 0.55, extraBounce: 0.25), value: engine.player.isPlaying)
                .allowsHitTesting(false)

            if let queueFloat {
                FloatingQueueRow(
                    floating: queueFloat,
                    bounds: CGRect(x: 0, y: insets.top, width: size.width, height: size.height - insets.top - insets.bottom)
                )
                .offset(x: rect.minX, y: rect.minY)
            }
        }
    }
}
