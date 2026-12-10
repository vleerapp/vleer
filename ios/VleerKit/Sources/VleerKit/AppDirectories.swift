import Foundation

public struct AppDirectories {
    public let data: URL
    public let config: URL
    public let cache: URL

    public static func standard() -> AppDirectories {
        let manager = FileManager.default
        let support = manager.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
        let caches = manager.urls(for: .cachesDirectory, in: .userDomainMask)[0]
        return AppDirectories(
            data: support.appendingPathComponent("vleer", isDirectory: true),
            config: support.appendingPathComponent("vleer-config", isDirectory: true),
            cache: caches.appendingPathComponent("vleer", isDirectory: true)
        )
    }
}
