import SwiftUI
import VleerKit

enum PlaylistPrompt {
    case create(adding: MenuTarget?)
    case rename(PlaylistInfo)
    case saveQueue

    var title: String {
        switch self {
        case .create: "Create Playlist"
        case .rename: "Rename Playlist"
        case .saveQueue: "Save Queue as Playlist"
        }
    }

    var action: String {
        switch self {
        case .create: "Create"
        case .rename: "Rename"
        case .saveQueue: "Save"
        }
    }

    var initialName: String {
        if case .rename(let playlist) = self {
            return playlist.name
        }
        return ""
    }
}

private struct PlaylistPromptModifier: ViewModifier {
    @Environment(Engine.self) private var engine
    @State private var name = ""

    func body(content: Content) -> some View {
        let prompt = engine.playlistPrompt
        content
            .alert(
                prompt?.title ?? "",
                isPresented: Binding(
                    get: { engine.playlistPrompt != nil },
                    set: { presented in
                        if !presented {
                            engine.playlistPrompt = nil
                        }
                    }
                ),
                presenting: prompt
            ) { prompt in
                TextField("Name", text: $name)
                Button("Cancel", role: .cancel) {}
                Button(prompt.action) {
                    engine.confirm(prompt, name: name)
                }
            }
            .onChange(of: prompt?.title) { _, _ in
                name = engine.playlistPrompt?.initialName ?? ""
            }
    }
}

extension Engine {
    func confirm(_ prompt: PlaylistPrompt, name: String) {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        let chosen = trimmed.isEmpty ? "New Playlist" : trimmed
        switch prompt {
        case .create(let target):
            guard let playlist = try? core.createPlaylist(name: chosen) else { return }
            if let target {
                load(target) { songs in
                    try? self.core.addToPlaylist(playlistId: playlist.id, songIds: songs.map(\.id))
                }
            } else {
                push(playlist)
            }
        case .rename(let playlist):
            guard !trimmed.isEmpty else { return }
            try? core.renamePlaylist(playlistId: playlist.id, name: trimmed)
        case .saveQueue:
            _ = try? core.saveQueueAsPlaylist(name: chosen)
        }
    }
}

extension View {
    func playlistPrompt() -> some View {
        modifier(PlaylistPromptModifier())
    }
}
