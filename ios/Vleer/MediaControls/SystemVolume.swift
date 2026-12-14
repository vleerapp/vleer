import AVFoundation
import MediaPlayer
import Observation
import SwiftUI

@MainActor
@Observable
final class SystemVolume {
    private(set) var value: Double
    @ObservationIgnored let view = MPVolumeView(frame: .zero)
    @ObservationIgnored private var observation: NSKeyValueObservation?

    init() {
        value = Double(AVAudioSession.sharedInstance().outputVolume)
        view.alpha = 0.01
        observation = AVAudioSession.sharedInstance().observe(\.outputVolume, options: [.new]) { [weak self] _, change in
            guard let volume = change.newValue else { return }
            Task { @MainActor [weak self] in
                self?.value = Double(volume)
            }
        }
    }

    func set(_ newValue: Double) {
        value = newValue
        view.subviews.compactMap { $0 as? UISlider }.first?.value = Float(newValue)
    }
}

struct SystemVolumeHost: UIViewRepresentable {
    let volume: SystemVolume

    func makeUIView(context: Context) -> MPVolumeView {
        volume.view
    }

    func updateUIView(_ view: MPVolumeView, context: Context) {}
}
