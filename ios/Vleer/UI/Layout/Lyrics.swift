import SwiftUI
import VleerKit

private enum LyricsLoad {
    case idle
    case loading
    case missing
    case ready(LyricsInfo)
}

private struct LyricsKey: Hashable {
    let songId: String?
    let visible: Bool
}

enum LyricsTiming {
    static let leadMin = 0.25
    static let leadMax = 0.6

    static func activeLine(_ lines: [LyricLine], at position: Double, start: (Int) -> Double) -> Int? {
        guard let index = lines.indices.reversed().first(where: { start($0) <= position }) else { return nil }
        if lines[index].text.isEmpty && !lines[index].gap {
            return index > 0 ? index - 1 : nil
        }
        return index
    }

    static func activeLine(_ lines: [LyricLine], at position: Double) -> Int? {
        activeLine(lines, at: position) { Double(lines[$0].at) }
    }

    static func lead(_ lines: [LyricLine], _ index: Int) -> Double {
        let at = Double(lines[index].at)
        let previousEnd = index > 0 ? Double(lines[index - 1].end ?? lines[index].at) : at
        return min(max(at - previousEnd, leadMin), leadMax)
    }

    static func ledLine(_ lines: [LyricLine], at position: Double) -> Int? {
        activeLine(lines, at: position) { Double(lines[$0].at) - lead(lines, $0) }
    }

    static func isSinging(_ lines: [LyricLine], _ index: Int, at position: Double) -> Bool {
        let line = lines[index]
        let end = line.end.map(Double.init)
            ?? (index + 1 < lines.count ? Double(lines[index + 1].at) : .greatestFiniteMagnitude)
        return position >= Double(line.at) && position < end
    }

    static func opacity(_ index: Int, active: Int?) -> Double {
        guard let active else { return 0.5 }
        let distance = abs(index - active)
        if distance == 0 {
            return 1
        }
        return max(0.38 - 0.11 * Double(distance - 1), 0.08)
    }
}

private struct SweepAttribute: TextAttribute {
    let word: Int
    let progress: Double
}

private struct SweepRenderer: TextRenderer {
    var dim: Double
    var animatableData: Double {
        get { dim }
        set { dim = newValue }
    }
    private let feather = 0.35

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        var widths: [Int: Double] = [:]
        for line in layout {
            for run in line {
                if let sweep = run[SweepAttribute.self] {
                    widths[sweep.word, default: 0] += run.typographicBounds.rect.width
                }
            }
        }
        var passed: [Int: Double] = [:]
        for line in layout {
            for run in line {
                guard let sweep = run[SweepAttribute.self] else {
                    context.draw(run)
                    continue
                }
                let rect = run.typographicBounds.rect
                let total = widths[sweep.word] ?? rect.width
                let before = passed[sweep.word, default: 0]
                passed[sweep.word] = before + rect.width
                draw(run, in: &context, rect: rect, progress: sweep.progress, total: total, before: before)
            }
        }
    }

    private func draw(
        _ run: Text.Layout.Run,
        in context: inout GraphicsContext,
        rect: CGRect,
        progress: Double,
        total: Double,
        before: Double
    ) {
        let edge = progress * (1 + feather) * total - before
        let solid = edge - feather * total
        if solid >= rect.width {
            context.draw(run)
            return
        }
        var base = context
        base.opacity *= dim
        guard progress > 0, edge > 0 else {
            base.draw(run)
            return
        }
        let start = CGPoint(x: rect.minX + solid, y: rect.midY)
        let end = CGPoint(x: rect.minX + edge, y: rect.midY)
        let band = Path(rect.insetBy(dx: 0, dy: -6))
        base.clipToLayer { mask in
            mask.fill(band, with: .linearGradient(Gradient(colors: [.clear, .white]), startPoint: start, endPoint: end))
        }
        base.draw(run)
        var lit = context
        lit.clipToLayer { mask in
            mask.fill(band, with: .linearGradient(Gradient(colors: [.white, .clear]), startPoint: start, endPoint: end))
        }
        lit.draw(run)
    }
}

struct LyricsPanel: View {
    @Environment(Engine.self) private var engine
    @State private var load = LyricsLoad.idle
    @State private var loadedId: String?

    var body: some View {
        let songId = engine.player.current?.id
        let visible = engine.playerPanel == .lyrics && engine.playerMounted
        Group {
            switch load {
            case .idle: message("No song playing")
            case .loading: message("Loading lyrics")
            case .missing: message("No lyrics found")
            case .ready(let lyrics):
                switch lyrics {
                case .instrumental: message("Instrumental")
                case .plain(let lines): PlainLyrics(lines: lines)
                case .synced(let lines): SyncedLyrics(lines: lines).id(loadedId)
                }
            }
        }
        .task(id: LyricsKey(songId: songId, visible: visible)) {
            guard visible else { return }
            guard let songId else {
                load = .idle
                loadedId = nil
                return
            }
            if loadedId == songId, case .ready = load {
                return
            }
            load = .loading
            loadedId = songId
            let core = engine.core
            let lyrics = await Task.detached { core.lyrics(songId: songId) }.value
            guard !Task.isCancelled else { return }
            load = lyrics.map { .ready($0) } ?? .missing
        }
    }

    private func message(_ text: String) -> some View {
        Text(text)
            .font(Theme.subtext)
            .foregroundStyle(Theme.textSecondary)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

private struct LyricsFade: View {
    var body: some View {
        VStack(spacing: 0) {
            LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom)
                .frame(height: 16)
            Rectangle().fill(Color.black)
            LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom)
                .frame(height: 160)
        }
    }
}

private struct PlainLyrics: View {
    let lines: [String]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                    Text(line.isEmpty ? " " : line)
                        .font(Theme.sectionTitle)
                        .foregroundStyle(Theme.text)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 3)
                }
            }
            .padding(.horizontal, Theme.playerMargin)
            .padding(.top, Theme.gap)
            .padding(.bottom, 160)
        }
        .mask(LyricsFade())
    }
}

private struct SyncedLyrics: View {
    @Environment(Engine.self) private var engine
    let lines: [LyricLine]

    @State private var active: Int?
    @State private var led: Int?
    @State private var detached = false
    @State private var lastScroll = Date.distantPast

    private let resyncAfter: TimeInterval = 3
    private let currentTop: CGFloat = 72
    @State private var position = ScrollPosition()
    @State private var tops: [Int: CGFloat] = [:]
    @State private var viewport: CGFloat = 0
    @State private var stackHeight: CGFloat = 0
    @State private var hold: (time: Double, since: Date)?
    @State private var quick = false

    private var tail: CGFloat {
        guard let last = lines.indices.last(where: { !lines[$0].text.isEmpty || lines[$0].gap }),
              let top = tops[last]
        else { return 0 }
        return max(viewport - currentTop - (stackHeight - top), 0)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(lines.indices, id: \.self) { index in
                    row(index)
                        .onGeometryChange(for: CGFloat.self) { proxy in
                            proxy.frame(in: .named("lyrics")).minY
                        } action: { top in
                            tops[index] = top
                        }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .coordinateSpace(name: "lyrics")
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { stackHeight = $0 }
            .padding(.horizontal, Theme.playerMargin)
            .padding(.top, currentTop)
            .padding(.bottom, tail)
        }
        .scrollPosition($position)
        .scrollIndicators(.hidden)
        .scrollDisabled(engine.sheetDragging)
        .mask(LyricsFade())
        .onScrollGeometryChange(for: Bool.self) { $0.contentOffset.y + $0.contentInsets.top <= 1 } action: { _, atTop in
            engine.lyricsAtTop = atTop
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { viewport = $0 }
        .onScrollPhaseChange { _, phase in
            if phase == .tracking || phase == .interacting || phase == .decelerating {
                detached = true
                lastScroll = .now
            }
        }
        .task(id: engine.playerPanel == .lyrics) {
            guard engine.playerPanel == .lyrics else { return }
            update()
            try? await Task.sleep(for: .milliseconds(60))
            follow(animated: false)
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(40))
                if update() && !detached {
                    follow(animated: true)
                }
                if detached && Date.now.timeIntervalSince(lastScroll) >= resyncAfter {
                    detached = false
                    follow(animated: true)
                }
            }
        }
    }

    @discardableResult
    private func update() -> Bool {
        var position = engine.player.livePosition
        if let held = hold {
            let landed = position >= held.time && position < held.time + 1
            if landed || engine.player.scrubbing || Date.now.timeIntervalSince(held.since) > 1.5 {
                hold = nil
            } else {
                position = held.time
            }
        }
        let nextLed = LyricsTiming.ledLine(lines, at: position)
        if nextLed != led {
            led = nextLed
        }
        let next = LyricsTiming.activeLine(lines, at: position)
        guard next != active else { return false }
        quick = engine.player.scrubbing || abs((next ?? 0) - (active ?? 0)) > 1
        active = next
        return true
    }

    private func follow(animated: Bool) {
        guard let active, let top = tops[active] else { return }
        withAnimation(animated ? .smooth(duration: quick ? 0.25 : 0.5) : nil) {
            position.scrollTo(y: max(top, 0))
        }
    }

    @ViewBuilder
    private func row(_ index: Int) -> some View {
        let line = lines[index]
        let sung = active == index || led == index
        let distance = abs(index - (active ?? index))
        let hidden = !detached && distance > 6
        let opacity = sung ? 1 : hidden ? 0 : LyricsTiming.opacity(index, active: active)
        let blur = detached || sung || hidden ? 0 : min(Double(distance), 4) * 1.8
        if line.text.isEmpty && !line.gap {
            Color.clear.frame(height: 18)
        } else {
            Button {
                detached = false
                hold = (Double(line.at), .now)
                engine.player.seek(to: Double(line.at) + 0.01)
            } label: {
                Group {
                    if line.text.isEmpty {
                        gapDots(index, opacity: opacity)
                    } else {
                        VStack(alignment: .leading, spacing: 6) {
                            text(index, sung: sung, opacity: opacity)
                                .font(Theme.pageTitle)
                            if !line.background.isEmpty {
                                background(index, sung: sung, opacity: opacity)
                                    .font(Theme.body)
                            }
                            if let secondary = line.secondary {
                                Text(secondary)
                                    .font(Theme.body)
                                    .foregroundStyle(Theme.text.opacity(opacity * 0.7))
                            }
                        }
                        .multilineTextAlignment(.leading)
                        .padding(.vertical, 14)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(SheetButtonStyle())
            .blur(radius: blur)
            .animation(.smooth(duration: quick ? 0.2 : sung ? 0.6 : 0.4), value: [opacity, blur, sung ? 1 : 0])
        }
    }

    @ViewBuilder
    private func text(_ index: Int, sung: Bool, opacity: Double) -> some View {
        let line = lines[index]
        if line.words.isEmpty {
            Text(line.text)
                .foregroundStyle(Theme.text)
                .opacity(opacity)
        } else {
            TimelineView(.animation(paused: !sung || !engine.player.isPlaying)) { _ in
                words(line.words, end: lineEnd(index), position: engine.player.livePosition)
                    .foregroundStyle(Theme.text)
                    .textRenderer(SweepRenderer(dim: sung ? 0.5 : 1))
            }
            .opacity(opacity)
        }
    }

    private func background(_ index: Int, sung: Bool, opacity: Double) -> some View {
        let voice = lines[index].background
        return TimelineView(.animation(paused: !sung || !engine.player.isPlaying)) { _ in
            words(voice, end: lineEnd(index), position: engine.player.livePosition)
                .foregroundStyle(Theme.textSecondary)
                .textRenderer(SweepRenderer(dim: sung ? 0.5 : 1))
        }
        .opacity(opacity)
    }

    private func lineEnd(_ index: Int) -> Double {
        let line = lines[index]
        return line.end.map(Double.init)
            ?? (index + 1 < lines.count ? Double(lines[index + 1].at) : (line.words.last.map { Double($0.at) + 1 } ?? Double(line.at)))
    }

    private func words(_ words: [LyricWord], end lineEnd: Double, position: Double) -> Text {
        var result = Text(verbatim: "")
        for (offset, word) in words.enumerated() {
            let end = offset + 1 < words.count ? Double(words[offset + 1].at) : max(lineEnd, Double(word.at) + 0.4)
            let progress = min(max((position - Double(word.at)) / max(end - Double(word.at), 0.001), 0), 1)
            let segment = Text(verbatim: word.text)
                .customAttribute(SweepAttribute(word: offset, progress: progress))
            result = Text("\(result)\(segment)")
        }
        return result
    }

    private func gapDots(_ index: Int, opacity: Double) -> some View {
        TimelineView(.animation(paused: active != index || !engine.player.isPlaying)) { _ in
            let progress: Double = {
                guard let active else { return 0 }
                if active > index {
                    return 1
                }
                guard active == index, index + 1 < lines.count else { return 0 }
                let at = Double(lines[index].at)
                let span = max(Double(lines[index + 1].at) - at, 0.001)
                return min(max((engine.player.livePosition - at) / span, 0), 1)
            }()
            HStack(spacing: 8) {
                ForEach(0..<3, id: \.self) { dot in
                    let lit = min(max(progress * 3 - Double(dot), 0), 1)
                    Circle()
                        .fill(Theme.text.opacity(opacity * (0.25 + 0.75 * lit)))
                        .frame(width: 12, height: 12)
                }
            }
            .frame(height: 42)
        }
    }
}
