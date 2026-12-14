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
