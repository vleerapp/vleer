import SwiftUI
import UIKit
import VleerKit

final class CoverStore: @unchecked Sendable {
    static let shared = CoverStore()
    private let cache = NSCache<NSString, UIImage>()
    private let lock = NSLock()
    private var loading: [String: (UUID, Task<UIImage?, Never>)] = [:]

    func cached(_ imageId: String) -> UIImage? {
        cache.object(forKey: imageId as NSString)
    }

    func load(_ imageId: String, core: VleerCore) async -> UIImage? {
        if let hit = cached(imageId) {
            return hit
        }
        let (token, request) = lock.withLock { () -> (UUID, Task<UIImage?, Never>) in
            if let active = loading[imageId] {
                return active
            }
            let token = UUID()
            let request = Task.detached(priority: .utility) { () -> UIImage? in
                guard let data = try? core.image(imageId: imageId) else { return nil }
                return UIImage(data: data)
            }
            loading[imageId] = (token, request)
            return (token, request)
        }
        let image = await request.value
        if let image {
            cache.setObject(image, forKey: imageId as NSString)
        }
        lock.withLock {
            if loading[imageId]?.0 == token {
                loading[imageId] = nil
            }
        }
        return image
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
            image = await CoverStore.shared.load(imageId, core: engine.core)
        }
    }
}

private struct CoverLoadKey: Hashable {
    let imageId: String?
    let version: Int
}
