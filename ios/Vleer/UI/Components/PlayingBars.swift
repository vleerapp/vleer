import SwiftUI

struct PlayingBars: View {
    @Environment(Engine.self) private var engine
    var side: CGFloat

    var body: some View {
        let scale = side / 36
        let inset = 5 * scale
        let gap = 3 * scale
        let barWidth = (side - inset * 2 - gap * 3) / 4
        if engine.appearance.visualizer {
            animated(side: side, scale: scale, inset: inset, gap: gap, barWidth: barWidth)
        }
    }

    private func animated(side: CGFloat, scale: CGFloat, inset: CGFloat, gap: CGFloat, barWidth: CGFloat) -> some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30.0, paused: !engine.player.isPlaying)) { _ in
            let levels = engine.player.isPlaying ? engine.player.bands() : [0, 0, 0, 0]
            HStack(alignment: .center, spacing: gap) {
                ForEach(0..<4, id: \.self) { index in
                    let fraction = min(max(CGFloat(levels[index]), 0.1), 0.8)
                    Rectangle()
                        .fill(Theme.text)
                        .frame(width: barWidth, height: side * fraction)
                }
            }
            .padding(inset)
            .frame(width: side, height: side, alignment: .center)
            .background(Color.black.opacity(0.5))
        }
        .allowsHitTesting(false)
    }
}
