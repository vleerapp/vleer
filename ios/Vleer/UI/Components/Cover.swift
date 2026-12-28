import SwiftUI
import UIKit
import VleerKit

final class CoverStore: @unchecked Sendable {
    static let shared = CoverStore()

    private final class Request: @unchecked Sendable {
        var waiters: [UUID: CheckedContinuation<UIImage?, Never>] = [:]
        var operation: Operation?
    }

    private let cache = NSCache<NSString, UIImage>()
    private let lock = NSLock()
    private var requests: [String: Request] = [:]
    private let queue: OperationQueue = {
        let queue = OperationQueue()
        queue.maxConcurrentOperationCount = 6
        queue.qualityOfService = .userInitiated
        return queue
    }()

    func cached(_ imageId: String) -> UIImage? {
        cache.object(forKey: imageId as NSString)
    }

    func load(_ imageId: String, core: VleerCore) async -> UIImage? {
        if let hit = cached(imageId) {
            return hit
        }
        let waiter = UUID()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                enqueue(imageId, waiter: waiter, continuation: continuation, core: core)
            }
        } onCancel: {
            drop(imageId, waiter: waiter)
        }
    }

    private func enqueue(_ imageId: String, waiter: UUID, continuation: CheckedContinuation<UIImage?, Never>, core: VleerCore) {
        lock.withLock {
            if let active = requests[imageId] {
                active.waiters[waiter] = continuation
                return
            }
            let request = Request()
            request.waiters[waiter] = continuation
            let operation = BlockOperation { [self] in
                let data = try? core.image(imageId: imageId)
                finish(imageId, request: request, image: data.flatMap(UIImage.init(data:)))
            }
            request.operation = operation
            requests[imageId] = request
            queue.addOperation(operation)
        }
    }

    private func finish(_ imageId: String, request: Request, image: UIImage?) {
        if let image {
            cache.setObject(image, forKey: imageId as NSString)
        }
        let waiters = lock.withLock {
            if requests[imageId] === request {
                requests[imageId] = nil
            }
            let waiters = Array(request.waiters.values)
            request.waiters = [:]
            return waiters
        }
        for continuation in waiters {
            continuation.resume(returning: image)
        }
    }

    private func drop(_ imageId: String, waiter: UUID) {
        let dropped = lock.withLock { () -> CheckedContinuation<UIImage?, Never>? in
            guard let request = requests[imageId], let continuation = request.waiters.removeValue(forKey: waiter) else {
                return nil
            }
            if request.waiters.isEmpty {
                request.operation?.cancel()
                requests[imageId] = nil
            }
            return continuation
        }
        dropped?.resume(returning: nil)
    }
}

struct CoverView: View {
    @Environment(Engine.self) private var engine
    let imageId: String?
    var size: CGFloat? = 48
    var circular = false

    @State private var image: UIImage?

    private var loadKey: CoverLoadKey {
        CoverLoadKey(imageId: imageId, version: engine.coversVersion)
    }

    var body: some View {
        Color.clear
            .aspectRatio(1, contentMode: .fit)
            .overlay {
                ZStack {
                    Theme.element
                    if let shown = imageId.flatMap(CoverStore.shared.cached) ?? image {
                        Image(uiImage: shown)
                            .resizable()
                            .scaledToFill()
                    } else {
                        DIcon(name: "note", color: Theme.textMuted, size: 24)
                    }
                }
            }
            .frame(width: size, height: size)
            .clipShape(circular ? AnyShape(Circle()) : AnyShape(Rectangle()))
        .task(id: loadKey) {
            guard let imageId else {
                image = nil
                return
            }
            for delay in [0, 1, 3, 8, 20] {
                if delay > 0 {
                    try? await Task.sleep(for: .seconds(delay))
                }
                if Task.isCancelled { return }
                let loaded = await CoverStore.shared.load(imageId, core: engine.core)
                if Task.isCancelled { return }
                image = loaded
                if loaded != nil { return }
            }
        }
    }
}

private struct CoverLoadKey: Hashable {
    let imageId: String?
    let version: Int
}
