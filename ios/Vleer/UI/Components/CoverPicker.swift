import PhotosUI
import SwiftUI
import VleerKit

private struct CoverPickerModifier: ViewModifier {
    @Environment(Engine.self) private var engine
    @State private var selection: PhotosPickerItem?

    func body(content: Content) -> some View {
        @Bindable var engine = engine
        content
            .photosPicker(isPresented: $engine.pickingCover, selection: $selection, matching: .images)
            .onChange(of: selection) { _, item in
                guard let item, let playlistId = engine.coverPlaylist else { return }
                selection = nil
                let core = engine.core
                Task.detached {
                    guard let data = try? await item.loadTransferable(type: Data.self),
                          let jpeg = Self.thumbnail(data)
                    else { return }
                    try? core.setPlaylistCover(playlistId: playlistId, jpeg: jpeg)
                }
            }
    }

    nonisolated private static func thumbnail(_ data: Data) -> Data? {
        guard let image = UIImage(data: data) else { return nil }
        let scale = min(1, 500 / max(image.size.width, image.size.height))
        let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        format.opaque = true
        return UIGraphicsImageRenderer(size: size, format: format).jpegData(withCompressionQuality: 0.9) { _ in
            image.draw(in: CGRect(origin: .zero, size: size))
        }
    }
}

extension View {
    func coverPicker() -> some View {
        modifier(CoverPickerModifier())
    }
}
