import MediaPlayer
import UIKit
import VleerKit

struct RemoteHandlers {
    var play: () -> Void
    var pause: () -> Void
    var toggle: () -> Void
    var next: () -> Void
    var previous: () -> Void
    var seek: (Double) -> Void
}

@MainActor
final class NowPlayingCenter {
    private var artworkTask: Task<Void, Never>?

    func install(handlers: RemoteHandlers) {
        let center = MPRemoteCommandCenter.shared()
        center.playCommand.addTarget { _ in
            handlers.play()
            return .success
        }
        center.pauseCommand.addTarget { _ in
            handlers.pause()
            return .success
        }
        center.togglePlayPauseCommand.addTarget { _ in
            handlers.toggle()
            return .success
        }
        center.nextTrackCommand.addTarget { _ in
            handlers.next()
            return .success
        }
        center.previousTrackCommand.addTarget { _ in
            handlers.previous()
            return .success
        }
        center.changePlaybackPositionCommand.addTarget { event in
            guard let event = event as? MPChangePlaybackPositionCommandEvent else {
                return .commandFailed
            }
            handlers.seek(event.positionTime)
            return .success
        }
    }

    func show(song: SongInfo, core: VleerCore) {
        artworkTask?.cancel()
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: song.title,
            MPMediaItemPropertyArtist: song.artist,
            MPMediaItemPropertyPlaybackDuration: Double(song.durationMs) / 1000,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: 0.0,
            MPNowPlayingInfoPropertyPlaybackRate: 1.0,
        ]
        if let album = song.album {
            info[MPMediaItemPropertyAlbumTitle] = album
        }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info

        guard let imageId = song.imageId else { return }
        artworkTask = Task {
            guard let image = await CoverStore.shared.load(imageId, core: core), !Task.isCancelled else { return }
            var updated = MPNowPlayingInfoCenter.default().nowPlayingInfo ?? info
            updated[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
            MPNowPlayingInfoCenter.default().nowPlayingInfo = updated
        }
    }

    func update(position: Double, isPlaying: Bool) {
        let center = MPNowPlayingInfoCenter.default()
        guard var info = center.nowPlayingInfo else { return }
        info[MPNowPlayingInfoPropertyElapsedPlaybackTime] = position
        info[MPNowPlayingInfoPropertyPlaybackRate] = isPlaying ? 1.0 : 0.0
        center.nowPlayingInfo = info
        center.playbackState = isPlaying ? .playing : .paused
    }

    func clear() {
        artworkTask?.cancel()
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        MPNowPlayingInfoCenter.default().playbackState = .stopped
    }
}
