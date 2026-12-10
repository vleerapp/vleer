import Foundation
import VleerKit

@MainActor
final class LocalFolders {
    static let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].path

    private static let bookmarksKey = "folders.bookmarks"
    private static let documentsKey = "folders.documents"

    private let defaults = UserDefaults.standard
    private var accessed: [String: URL] = [:]

    static func displayName(_ path: String) -> String {
        path == documents ? "On My iPhone/Vleer" : URL(fileURLWithPath: path).lastPathComponent
    }

    private var bookmarks: [String: Data] {
        get { defaults.dictionary(forKey: Self.bookmarksKey) as? [String: Data] ?? [:] }
        set { defaults.set(newValue, forKey: Self.bookmarksKey) }
    }

    func restore(core: VleerCore) {
        var restored: [String: Data] = [:]
        for (path, data) in bookmarks {
            var stale = false
            guard let url = try? URL(resolvingBookmarkData: data, bookmarkDataIsStale: &stale),
                  url.startAccessingSecurityScopedResource()
            else {
                restored[path] = data
                continue
            }
            if url.path != path, (try? core.relocateScanFolder(old: path, new: url.path)) == nil {
                url.stopAccessingSecurityScopedResource()
                restored[path] = data
                continue
            }
            accessed[url.path] = url
            restored[url.path] = stale ? (try? url.bookmarkData()) ?? data : data
        }
        bookmarks = restored

        let documents = Self.documents
        if let old = defaults.string(forKey: Self.documentsKey), old != documents,
           (try? core.relocateScanFolder(old: old, new: documents)) == nil {
            return
        }
        defaults.set(documents, forKey: Self.documentsKey)
        core.addScanFolder(path: documents)
    }

    func isAvailable(_ path: String) -> Bool {
        path == Self.documents || accessed[path] != nil
    }

    func add(_ url: URL, core: VleerCore) {
        guard remember(url) else { return }
        core.addScanFolder(path: url.path)
    }

    func replace(_ path: String, with url: URL, core: VleerCore) async {
        let new = url.path
        let taken = core.scanFolders().contains { $0.path == new }
        guard !taken, remember(url) else { return }
        let moved = await Task.detached {
            (try? core.relocateScanFolder(old: path, new: new)) != nil
        }.value
        if moved {
            forget(path)
            core.rescan()
        } else {
            forget(new)
        }
    }

    func remove(_ path: String, core: VleerCore) {
        core.removeScanFolder(path: path)
        forget(path)
    }

    private func remember(_ url: URL) -> Bool {
        guard url.path != Self.documents, url.startAccessingSecurityScopedResource(),
              let data = try? url.bookmarkData()
        else { return false }
        accessed[url.path] = url
        bookmarks[url.path] = data
        return true
    }

    private func forget(_ path: String) {
        accessed.removeValue(forKey: path)?.stopAccessingSecurityScopedResource()
        bookmarks.removeValue(forKey: path)
    }
}
