import SwiftUI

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
    var cancelled = false
    var onEditingChanged: (Bool) -> Void = { _ in }

    @State private var editing = false
    @State private var initial: Double?

    var body: some View {
        GeometryReader { proxy in
            let length = vertical ? proxy.size.height : proxy.size.width
            DashedTrack(progress: (value - range.lowerBound) / (range.upperBound - range.lowerBound), vertical: vertical)
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { drag in
                            guard !cancelled else { return }
                            if !editing {
                                initial = value
                                editing = true
                                onEditingChanged(true)
                            }
                            let position = vertical ? length - drag.location.y : drag.location.x
                            let fraction = max(0, min(1, position / max(length, 1)))
                            value = range.lowerBound + fraction * (range.upperBound - range.lowerBound)
                        }
                        .onEnded { _ in
                            editing = false
                            initial = nil
                            onEditingChanged(false)
                        }
                )
                .onChange(of: cancelled) { _, now in
                    guard now, let initial else { return }
                    value = initial
                    editing = false
                    self.initial = nil
                    onEditingChanged(false)
                }
        }
    }
}
