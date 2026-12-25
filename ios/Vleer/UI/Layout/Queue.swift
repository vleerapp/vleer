import SwiftUI
import VleerKit

struct QueueItem: Identifiable {
    let id = UUID()
    let song: SongInfo
}

@MainActor
enum QueueCache {
    static var items: [QueueItem] = []
    static var currentIndex: Int?
}

struct QueueFloat {
    let song: SongInfo
    let frame: CGRect
    var lifted = true
    var settling = false
}

struct SnapToCurrent: ScrollTargetBehavior {
    var lower: CGFloat?

    func updateTarget(_ target: inout ScrollTarget, context: TargetContext) {
        guard let lower else { return }
        let maxOffset = max(0, context.contentSize.height - context.containerSize.height)
        let limit = min(lower, maxOffset)
        if target.rect.minY < limit {
            target.rect.origin.y = limit
        }
    }
}

struct QueuePanel: View {
    @Environment(Engine.self) private var engine
    @Binding var floating: QueueFloat?

    init(floating: Binding<QueueFloat?>) {
        _floating = floating
        let cached = QueueCache.items
        _items = State(initialValue: cached)
        _currentID = State(initialValue: QueueCache.currentIndex.flatMap { cached.indices.contains($0) ? cached[$0].id : nil })
        _position = State(initialValue: ScrollPosition(y: CGFloat(QueueCache.currentIndex ?? 0) * 52))
    }
    @State private var items: [QueueItem] = []
    @State private var currentID: UUID?
    @State private var dragID: UUID?
    @State private var dragOrigin = 0
    @State private var grabOffset: CGFloat = 0
    @State private var grabX: CGFloat = 0
    @State private var fingerX: CGFloat = 0
    @GestureState private var touching = false
    @State private var lifted = false
    @State private var settling = false
    @State private var fingerY: CGFloat = 0
    @State private var listFrame = CGRect.zero
    @State private var offset: CGFloat = 0
    @State private var contentHeight: CGFloat = 0
    @State private var position = ScrollPosition()
    @State private var scrollTask: Task<Void, Never>?
    @State private var hover = 0

    private let selection = UISelectionFeedbackGenerator()
    private let buttonsHeight: CGFloat = 44
    private let fade: CGFloat = 16
    private let rowHeight: CGFloat = Theme.rowArt
    private let spacing: CGFloat = 8
    private let edge: CGFloat = 16
    private var pitch: CGFloat { rowHeight + spacing }
    private var currentIndex: Int? {
        currentID.flatMap { id in items.firstIndex { $0.id == id } }
    }

    private func scrollToCurrent(animated: Bool) {
        guard dragID == nil else { return }
        let target = CGFloat(currentIndex ?? 0) * pitch
        if animated {
            withAnimation(.smooth(duration: 0.4)) {
                position.scrollTo(y: target)
            }
        } else {
            position.scrollTo(y: target)
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: Theme.gapSmall) {
                modeButton("shuffle", on: engine.shuffleOn) { engine.toggleShuffle() }
                modeButton(
                    engine.repeatMode == .one ? "replay-1" : "replay",
                    on: engine.repeatMode != .off
                ) { engine.cycleRepeat() }
                Spacer()
                modeButton("plus", on: false) { engine.playlistPrompt = .saveQueue }
                    .accessibilityLabel("Save Queue as Playlist")
                    .disabled(items.isEmpty)
                modeButton("eraser", on: false) { engine.core.queueClearUpcoming() }
                    .accessibilityLabel("Clear Queue")
                    .disabled(items.count < 2)
            }
            .frame(height: buttonsHeight)

            if items.isEmpty {
                Text("Queue is empty")
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(spacing: spacing) {
                        ForEach(Array(items.enumerated()), id: \.element.id) { index, item in
                            row(item, index: index)
                        }
                    }
                    .padding(.vertical, edge)
                }
                .scrollPosition($position)
                .scrollDisabled(dragID != nil || engine.sheetDragging)
                .scrollTargetBehavior(SnapToCurrent(lower: dragID == nil ? CGFloat(currentIndex ?? 0) * pitch : nil))
                .onChange(of: currentIndex) { old, new in
                    if new != nil {
                        scrollToCurrent(animated: old != nil)
                    }
                }
                .onChange(of: engine.playerPanel) { _, panel in
                    if panel == .queue {
                        scrollToCurrent(animated: false)
                    }
                }
                .simultaneousGesture(reorder)
                .onChange(of: touching) { _, value in
                    if !value, dragID != nil {
                        finishDrag()
                    }
                }
                .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y } action: { _, value in
                    offset = value
                    engine.queueAtTop = value <= CGFloat(currentIndex ?? 0) * pitch + 1
                }
                .onScrollGeometryChange(for: CGFloat.self) { $0.contentSize.height } action: { _, value in
                    contentHeight = value
                }
                .onGeometryChange(for: CGRect.self) { proxy in
                    proxy.frame(in: .named("sheet"))
                } action: { listFrame = $0 }
                .mask(
                    VStack(spacing: 0) {
                        LinearGradient(colors: [.clear, .black], startPoint: .top, endPoint: .bottom)
                            .frame(height: fade)
                        Rectangle().fill(Color.black)
                        LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom)
                            .frame(height: fade)
                    }
                )
            }
        }
        .task(id: engine.queueVersion) {
            guard dragID == nil else { return }
            let core = engine.core
            guard let snapshot = try? await Task.detached(operation: { try core.queueState() }).value else { return }
            guard dragID == nil else { return }
            let first = items.isEmpty
            let fresh = snapshot.items
            if items.map(\.song.id) != fresh.map(\.id) {
                items = fresh.map { QueueItem(song: $0) }
            }
            currentID = snapshot.currentIndex.flatMap { index in
                items.indices.contains(Int(index)) ? items[Int(index)].id : nil
            }
            QueueCache.items = items
            QueueCache.currentIndex = snapshot.currentIndex.map { Int($0) }
            if first {
                try? await Task.sleep(for: .milliseconds(80))
                scrollToCurrent(animated: false)
            }
        }
    }

    private func rowContent(_ song: SongInfo, current: Bool) -> some View {
        HStack(spacing: Theme.gap) {
            CoverView(imageId: song.imageId, size: rowHeight)
                .overlay {
                    if current {
                        PlayingBars(side: rowHeight)
                    }
                }
            VStack(alignment: .leading, spacing: 2) {
                Text(song.title)
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                Text(song.artist)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
            Spacer(minLength: Theme.gapSmall)
        }
    }

    private func row(_ item: QueueItem, index: Int) -> some View {
        HStack(spacing: Theme.gap) {
            Button {
                engine.player.jump(to: index)
            } label: {
                rowContent(item.song, current: item.id == currentID)
                    .contentShape(Rectangle())
            }
            .buttonStyle(SheetButtonStyle())
            QueueGrip()
        }
        .frame(height: rowHeight)
        .opacity(dragID == item.id ? 0 : 1)
        .menu(.song(item.song, queueIndex: index))
        .offset(y: shift(index) * pitch)
        .animation(settling ? nil : .spring(duration: 0.32, bounce: 0.12), value: shift(index))
    }

    private func shift(_ index: Int) -> CGFloat {
        guard dragID != nil, !settling else { return 0 }
        if index > dragOrigin && index <= hover { return -1 }
        if index >= hover && index < dragOrigin { return 1 }
        return 0
    }

    private var reorder: some Gesture {
        DragGesture(minimumDistance: 0, coordinateSpace: .named("sheet"))
            .updating($touching) { _, state, _ in state = true }
            .onChanged { value in
                guard !settling else { return }
                fingerY = value.location.y
                fingerX = value.location.x
                if dragID == nil {
                    let start = value.startLocation
                    guard start.x >= listFrame.maxX - 52,
                        start.y >= listFrame.minY + edge / 2, start.y <= listFrame.maxY - edge / 2
                    else { return }
                    let contentY = start.y - listFrame.minY + offset - edge
                    let index = Int((contentY / pitch).rounded(.down))
                    guard items.indices.contains(index), contentY - CGFloat(index) * pitch <= rowHeight else { return }
                    dragID = items[index].id
                    dragOrigin = index
                    hover = index
                    grabOffset = contentY - CGFloat(index) * pitch
                    grabX = start.x - listFrame.minX
                    lifted = false
                    UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                    selection.prepare()
                    startAutoscroll()
                    update()
                    DispatchQueue.main.async {
                        withAnimation(.spring(duration: 0.3, bounce: 0.35)) {
                            lifted = true
                            update()
                        }
                    }
                    return
                }
                update()
            }
            .onEnded { _ in
                if dragID != nil {
                    finishDrag()
                }
            }
    }

    private func update() {
        guard let dragID else { return }
        let contentY = fingerY - grabOffset + rowHeight / 2 - listFrame.minY + offset - edge
        let target = max(0, min(items.count - 1, Int((contentY / pitch).rounded(.down))))
        if target != hover {
            hover = target
            selection.selectionChanged()
            selection.prepare()
        }
        if let song = items.first(where: { $0.id == dragID })?.song {
            floating = QueueFloat(
                song: song,
                frame: CGRect(x: fingerX - grabX, y: fingerY - grabOffset, width: listFrame.width, height: rowHeight),
                lifted: lifted
            )
        }
    }

    private func finishDrag() {
        guard let dragID, !settling else { return }
        scrollTask?.cancel()
        scrollTask = nil
        settling = true
        let final = hover
        if final != dragOrigin, items.indices.contains(dragOrigin) {
            let moved = items.remove(at: dragOrigin)
            items.insert(moved, at: final)
            engine.core.moveInQueue(from: UInt32(dragOrigin), to: UInt32(final))
        }
        UIImpactFeedbackGenerator(style: .light).impactOccurred()
        if let song = items.first(where: { $0.id == dragID })?.song {
            let slotY = listFrame.minY + edge + CGFloat(final) * pitch - offset
            let clamped = max(listFrame.minY - rowHeight, min(listFrame.maxY, slotY))
            withAnimation(.smooth(duration: 0.24)) {
                lifted = false
                floating = QueueFloat(
                    song: song,
                    frame: CGRect(x: listFrame.minX, y: clamped, width: listFrame.width, height: rowHeight),
                    lifted: false,
                    settling: true
                )
            }
        }
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(250))
            floating = nil
            self.dragID = nil
            settling = false
        }
    }

    private func startAutoscroll() {
        scrollTask?.cancel()
        scrollTask = Task { @MainActor in
            var held: CGFloat = 0
            var velocity: CGFloat = 0
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(16))
                guard dragID != nil, listFrame.height > 0 else { continue }
                let zone: CGFloat = 96
                let topDistance = fingerY - listFrame.minY
                let bottomDistance = listFrame.maxY - fingerY
                var depth: CGFloat = 0
                if topDistance < zone {
                    depth = -min(2, (zone - topDistance) / zone)
                } else if bottomDistance < zone {
                    depth = min(2, (zone - bottomDistance) / zone)
                }
                held = abs(depth) > 0.5 ? held + 0.016 : 0
                let target = depth * abs(depth) * 600 * (1 + min(1.5, held / 1.5))
                velocity += (target - velocity) * 0.128
                guard abs(velocity) > 1 else { continue }
                let maxOffset = max(0, contentHeight - listFrame.height)
                let next = max(0, min(maxOffset, offset + velocity * 0.016))
                if next != offset {
                    position.scrollTo(y: next)
                    offset = next
                    update()
                }
            }
        }
    }

    private func modeButton(_ icon: String, on: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            DIcon(name: icon, color: on ? Theme.accent : Theme.text)
                .frame(width: 52, height: Theme.controlLabel)
        }
        .buttonStyle(.glass)
        .buttonBorderShape(.capsule)
    }
}

struct QueueGrip: View {
    var body: some View {
        VStack(spacing: 4) {
            ForEach(0..<3, id: \.self) { _ in
                Rectangle()
                    .fill(Theme.textSecondary)
                    .frame(width: 18, height: 2)
            }
        }
        .frame(width: 44, height: 44)
        .contentShape(Rectangle())
    }
}

struct FloatingQueueRow: View {
    let floating: QueueFloat
    let bounds: CGRect

    private var position: CGPoint {
        let width = floating.frame.width
        let x = max(bounds.minX - width * 0.3, min(bounds.maxX - width * 0.7, floating.frame.minX))
        let y = max(bounds.minY, min(bounds.maxY - floating.frame.height, floating.frame.minY))
        return CGPoint(x: x, y: y)
    }

    var body: some View {
        HStack(spacing: Theme.gap) {
            CoverView(imageId: floating.song.imageId, size: Theme.rowArt)
            VStack(alignment: .leading, spacing: 2) {
                Text(floating.song.title)
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .lineLimit(1)
                Text(floating.song.artist)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
            }
            Spacer(minLength: Theme.gapSmall)
            QueueGrip()
        }
        .frame(width: floating.frame.width, height: floating.frame.height)
        .background(Theme.element.opacity(floating.lifted ? 1 : 0), ignoresSafeAreaEdges: [])
        .shadow(color: .black.opacity(floating.lifted ? 0.4 : 0), radius: 14, y: 6)
        .scaleEffect(floating.lifted ? 1.04 : 1)
        .offset(x: position.x, y: position.y)
        .animation(floating.settling ? .smooth(duration: 0.24) : nil, value: floating.frame)
        .allowsHitTesting(false)
    }
}
