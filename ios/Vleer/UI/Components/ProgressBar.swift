import SwiftUI

struct DesktopProgressBar: View {
    var position: Double
    var duration: Double
    var cancelled = false
    var onScrub: (Double) -> Void
    var onCommit: (Double) -> Void
    var onCancel: () -> Void = {}

    @State private var dragPosition: Double?
    @GestureState private var touching = false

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
                    .updating($touching) { _, state, _ in state = true }
                    .onChanged { drag in
                        guard !cancelled else { return }
                        let fraction = max(0, min(1, drag.location.x / max(proxy.size.width, 1)))
                        let value = fraction * duration
                        dragPosition = value
                        onScrub(value)
                    }
                    .onEnded { _ in commit() }
            )
            .onDisappear(perform: commit)
            .onChange(of: cancelled) { _, value in
                if value {
                    commit()
                }
            }
            .onChange(of: touching) { _, value in
                if !value {
                    commit()
                }
            }
        }
        .frame(height: 28)
    }

    private func commit() {
        guard let value = dragPosition else { return }
        dragPosition = nil
        if cancelled {
            onCancel()
        } else {
            onCommit(value)
        }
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
