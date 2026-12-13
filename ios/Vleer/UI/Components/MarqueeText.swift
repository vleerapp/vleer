import SwiftUI

struct MarqueeText: View {
    let text: String
    var font: Font = Theme.body
    var color: Color = Theme.text
    var speed: CGFloat = 30
    var gap: CGFloat = 32
    var fade: CGFloat = 8
    var pause: Double = 2
    var bleed: CGFloat = 0

    @State private var container: CGFloat = 0
    @State private var content: CGFloat = 0
    @State private var origin = Date()

    private var overflows: Bool {
        content > container + 1 && container > 0
    }

    var body: some View {
        Text(text)
            .font(font)
            .lineLimit(1)
            .hidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { container = $0 }
            .overlay(alignment: .leading) {
                Group {
                    if overflows {
                        scrolling
                    } else {
                        label.frame(width: container, alignment: .leading)
                    }
                }
                .background(alignment: .leading) {
                    label
                        .hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { content = $0 }
                }
            }
            .onChange(of: text) { _, _ in origin = Date() }
    }

    private var label: some View {
        Text(text)
            .font(font)
            .foregroundStyle(color)
            .lineLimit(1)
            .fixedSize()
    }

    private var scrolling: some View {
        let cycle = content + gap
        let travel = Double(cycle / speed)
        return TimelineView(.animation) { context in
            let elapsed = context.date.timeIntervalSince(origin)
            let phase = elapsed.truncatingRemainder(dividingBy: pause + travel)
            let unit = max(0, min(1, (phase - pause) / travel))
            let eased = 0.5 - 0.5 * cos(Double.pi * unit)
            let offset = -CGFloat(eased) * cycle
            HStack(spacing: gap) {
                label
                label
            }
            .offset(x: offset + bleed)
            .frame(width: container + bleed, alignment: .leading)
            .clipped()
            .mask(mask(strength: max(0, min(1, -offset / fade, (cycle + offset) / fade))))
            .padding(.leading, -bleed)
        }
    }

    private func mask(strength: CGFloat) -> some View {
        let total = max(container + bleed, 1)
        let edge = min(0.5, fade / total)
        let lead = bleed > 0
        return LinearGradient(
            stops: [
                .init(color: .black.opacity(lead ? 0 : 1 - strength), location: 0),
                .init(color: .black, location: lead ? min(0.5, (bleed + fade * strength) / total) : edge * strength),
                .init(color: .black, location: 1 - edge),
                .init(color: .clear, location: 1),
            ],
            startPoint: .leading,
            endPoint: .trailing
        )
    }
}
