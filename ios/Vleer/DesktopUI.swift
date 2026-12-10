import SwiftUI

struct DIcon: View {
    let name: String
    var color: Color = Theme.textSecondary
    var size: CGFloat = Theme.icon

    var body: some View {
        ZStack {
            Image(name)
                .renderingMode(.template)
                .resizable()
                .scaledToFit()
                .frame(width: size, height: size)
                .id(name)
                .transition(.blurReplace)
        }
        .foregroundStyle(color)
        .animation(.smooth(duration: 0.25), value: name)
        .animation(.smooth(duration: 0.25), value: color)
    }
}

struct PlayPauseShape: Shape {
    var progress: CGFloat

    var animatableData: CGFloat {
        get { progress }
        set { progress = newValue }
    }

    private static let playBar: [CGPoint] = [
        CGPoint(x: 5.333, y: 2.667), CGPoint(x: 6.667, y: 2.667),
        CGPoint(x: 6.667, y: 13.333), CGPoint(x: 5.333, y: 13.333),
    ]
    private static let playHead: [CGPoint] = [
        CGPoint(x: 6.667, y: 4), CGPoint(x: 8, y: 4), CGPoint(x: 8, y: 6), CGPoint(x: 9.333, y: 6),
        CGPoint(x: 9.333, y: 7.333), CGPoint(x: 10.667, y: 7.333), CGPoint(x: 10.667, y: 8.667),
        CGPoint(x: 9.333, y: 8.667), CGPoint(x: 9.333, y: 10), CGPoint(x: 8, y: 10),
        CGPoint(x: 8, y: 12), CGPoint(x: 6.667, y: 12),
    ]
    private static let pauseLeft: [CGPoint] = [
        CGPoint(x: 3.333, y: 2.667), CGPoint(x: 6.667, y: 2.667),
        CGPoint(x: 6.667, y: 13.333), CGPoint(x: 3.333, y: 13.333),
    ]
    private static let pauseRight: [CGPoint] = [
        CGPoint(x: 9.333, y: 2.667), CGPoint(x: 11, y: 2.667), CGPoint(x: 12.667, y: 2.667),
        CGPoint(x: 12.667, y: 6.222), CGPoint(x: 12.667, y: 9.778), CGPoint(x: 12.667, y: 13.333),
        CGPoint(x: 11, y: 13.333), CGPoint(x: 9.333, y: 13.333),
        CGPoint(x: 9.333, y: 10.667), CGPoint(x: 9.333, y: 8), CGPoint(x: 9.333, y: 5.333),
        CGPoint(x: 9.333, y: 4),
    ]

    func path(in rect: CGRect) -> Path {
        let scale = min(rect.width, rect.height) / 16
        let offsetX = rect.minX + (rect.width - 16 * scale) / 2
        let offsetY = rect.minY + (rect.height - 16 * scale) / 2
        var path = Path()
        for (from, to) in [(Self.playBar, Self.pauseLeft), (Self.playHead, Self.pauseRight)] {
            for (index, start) in from.enumerated() {
                let end = index < to.count ? to[index] : to[to.count - 1]
                let point = CGPoint(
                    x: offsetX + (start.x + (end.x - start.x) * progress) * scale,
                    y: offsetY + (start.y + (end.y - start.y) * progress) * scale
                )
                if index == 0 {
                    path.move(to: point)
                } else {
                    path.addLine(to: point)
                }
            }
            path.closeSubpath()
        }
        return path
    }
}

struct PlayPauseIcon: View {
    let isPlaying: Bool
    var color: Color = Theme.text
    var size: CGFloat = Theme.icon

    var body: some View {
        PlayPauseShape(progress: isPlaying ? 1 : 0)
            .fill(color)
            .frame(width: size, height: size)
            .animation(.smooth(duration: 0.3), value: isPlaying)
    }
}

enum DesktopButtonVariant {
    case standard
    case accent
}

struct DesktopButton: View {
    let title: String
    var icon: String?
    var variant: DesktopButtonVariant = .standard
    let action: () -> Void

    var body: some View {
        switch variant {
        case .accent:
            Button(action: action) { label(color: Theme.background) }
                .buttonStyle(.glassProminent)
                .tint(Theme.accent)
                .buttonBorderShape(.capsule)
                .controlSize(.regular)
        case .standard:
            Button(action: action) { label(color: Theme.text) }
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
        .frame(maxWidth: .infinity, minHeight: Theme.controlLabel)
    }
}

struct LibraryPlayShuffleBar: View {
    let onPlay: () -> Void
    let onShuffle: () -> Void

    var body: some View {
        GlassEffectContainer(spacing: Theme.gap) {
            HStack(spacing: Theme.gap) {
                DesktopButton(title: "Play", icon: "play", variant: .accent, action: onPlay)
                DesktopButton(title: "Shuffle", icon: "shuffle", action: onShuffle)
            }
        }
    }
}

struct PlayShuffleBar: View {
    let onPlay: () -> Void
    let onShuffle: () -> Void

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
            .frame(maxWidth: .infinity)
        }
    }
}

struct DesktopSwitch: View {
    @Binding var isOn: Bool

    var body: some View {
        ZStack(alignment: isOn ? .trailing : .leading) {
            Rectangle().fill(Theme.background)
            Rectangle()
                .fill(isOn ? Theme.accent : Theme.elementHover)
                .frame(width: 28, height: 20)
                .padding(3)
        }
        .frame(width: 62, height: 26)
        .contentShape(Rectangle())
        .onTapGesture {
            withAnimation(.snappy(duration: 0.15)) {
                isOn.toggle()
            }
        }
    }
}

struct SectionTitle: View {
    let title: String

    var body: some View {
        Text(title)
            .font(Theme.heading)
            .foregroundStyle(Theme.text)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

struct DashedTrack: View {
    var progress: Double
    var vertical = false

    var body: some View {
        GeometryReader { proxy in
            let length = vertical ? proxy.size.height : proxy.size.width
            let thumbWidth: CGFloat = vertical ? 16 : 10
            let thumbHeight: CGFloat = vertical ? 10 : 16
            let thumbLength = vertical ? thumbHeight : thumbWidth
            let fraction = max(0, min(1, progress))
            let thumbOffset = (length - thumbLength) * fraction
            let filledLength = thumbOffset + thumbLength / 2
            ZStack(alignment: vertical ? .bottom : .leading) {
                line(length: length, size: proxy.size)
                    .stroke(Theme.border, style: StrokeStyle(lineWidth: 2, dash: [4, 4]))
                line(length: filledLength, size: proxy.size)
                    .stroke(Theme.accent, style: StrokeStyle(lineWidth: 2, dash: [4, 4]))
                Rectangle()
                    .fill(Theme.text)
                    .frame(width: thumbWidth, height: thumbHeight)
                    .offset(x: vertical ? 0 : thumbOffset, y: vertical ? -thumbOffset : 0)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: vertical ? .bottom : .leading)
        }
    }

    private func line(length: CGFloat, size: CGSize) -> Path {
        Path { path in
            if vertical {
                path.move(to: CGPoint(x: size.width / 2, y: size.height))
                path.addLine(to: CGPoint(x: size.width / 2, y: size.height - length))
            } else {
                path.move(to: CGPoint(x: 0, y: size.height / 2))
                path.addLine(to: CGPoint(x: length, y: size.height / 2))
            }
        }
    }
}

struct DashedSlider: View {
    @Binding var value: Double
    var range: ClosedRange<Double> = 0...1
    var vertical = false
    var onEditingChanged: (Bool) -> Void = { _ in }

    @State private var editing = false

    var body: some View {
        GeometryReader { proxy in
            let length = vertical ? proxy.size.height : proxy.size.width
            DashedTrack(progress: (value - range.lowerBound) / (range.upperBound - range.lowerBound), vertical: vertical)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { drag in
                            if !editing {
                                editing = true
                                onEditingChanged(true)
                            }
                            let position = vertical ? length - drag.location.y : drag.location.x
                            let fraction = max(0, min(1, position / max(length, 1)))
                            value = range.lowerBound + fraction * (range.upperBound - range.lowerBound)
                        }
                        .onEnded { _ in
                            editing = false
                            onEditingChanged(false)
                        }
                )
        }
    }
}

struct DesktopProgressBar: View {
    var position: Double
    var duration: Double
    var onScrub: (Double) -> Void
    var onCommit: (Double) -> Void

    @State private var dragPosition: Double?

    var body: some View {
        GeometryReader { proxy in
            let shown = dragPosition ?? position
            let fraction = duration > 0 ? max(0, min(1, shown / duration)) : 0
            let filled = proxy.size.width * fraction
            ZStack(alignment: .leading) {
                Rectangle().fill(Theme.element)
                Rectangle().fill(Theme.accent).frame(width: max(filled, fraction > 0 ? 1 : 0))
                timeLabels
                    .foregroundStyle(Theme.accent)
                timeLabels
                    .foregroundStyle(Theme.background)
                    .mask(alignment: .leading) {
                        Rectangle().frame(width: filled)
                    }
            }
            .frame(height: 28)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { drag in
                        let fraction = max(0, min(1, drag.location.x / max(proxy.size.width, 1)))
                        let value = fraction * duration
                        dragPosition = value
                        onScrub(value)
                    }
                    .onEnded { _ in
                        if let value = dragPosition {
                            onCommit(value)
                        }
                        dragPosition = nil
                    }
            )
        }
        .frame(height: 28)
    }

    private var timeLabels: some View {
        HStack {
            Text(formatSeconds(dragPosition ?? position))
            Spacer()
            Text(formatSeconds(duration))
        }
        .font(Theme.caption)
        .padding(.horizontal, 8)
    }
}
