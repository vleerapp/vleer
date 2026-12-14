import SwiftUI

@MainActor
final class MarqueeGroup {
    static let initialDelay: TimeInterval = 5
    static let restartDelay: TimeInterval = 3

    private var travels: [UUID: Double] = [:]
    private var members: Set<UUID> = []
    private(set) var origin = Date()

    func join(_ id: UUID) {
        if members.isEmpty {
            origin = Date()
        }
        members.insert(id)
    }

    func leave(_ id: UUID) {
        members.remove(id)
        travels[id] = nil
    }

    func reset() {
        origin = Date()
    }

    func report(_ id: UUID, travel: Double) {
        travels[id] = travel
    }

    func progress(appeared: Date, travel: Double, now: Date) -> Double {
        let round = (travels.values.max() ?? travel) + Self.restartDelay
        let base = origin.addingTimeInterval(Self.initialDelay)
        let elapsed = now.timeIntervalSince(base)
        guard elapsed >= 0, round > 0 else { return 0 }
        let index = floor(elapsed / round)
        let started = base.addingTimeInterval(index * round)
        guard started >= appeared.addingTimeInterval(Self.initialDelay - 0.5) else { return 0 }
        let within = elapsed - index * round
        return within >= travel ? 1 : within / travel
    }
}

private struct MarqueeGroupKey: @preconcurrency EnvironmentKey {
    @MainActor static let defaultValue = MarqueeGroup()
}

extension EnvironmentValues {
    var marqueeGroup: MarqueeGroup {
        get { self[MarqueeGroupKey.self] }
        set { self[MarqueeGroupKey.self] = newValue }
    }
}

struct MarqueeScope<Content: View>: View {
    @State private var group = MarqueeGroup()
    @ViewBuilder let content: () -> Content

    var body: some View {
        content().environment(\.marqueeGroup, group)
    }
}

struct MarqueeText: View {
    @Environment(\.marqueeGroup) private var group
    let text: String
    var font: Font = Theme.body
    var color: Color = Theme.text
    var speed: CGFloat = 30
    var gap: CGFloat = 32
    var fade: CGFloat = 8
    var bleed: CGFloat = 0

    @State private var container: CGFloat = 0
    @State private var content: CGFloat = 0
    @State private var identity = UUID()
    @State private var appeared = Date()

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
            .onAppear {
                appeared = Date()
                group.join(identity)
            }
            .onDisappear { group.leave(identity) }
            .onChange(of: text) { _, _ in
                appeared = Date()
                group.reset()
            }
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
            let _ = group.report(identity, travel: travel)
            let unit = group.progress(appeared: appeared, travel: travel, now: context.date)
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
