import SwiftUI
import VleerKit

struct AppearanceView: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        let appearance = engine.appearance
        SettingsPage(title: "Appearance") {
            SettingsSection(title: "Visualizer") {
                SettingsToggleRow(
                    title: "Show playing animation",
                    detail: "Animate bars next to the current song",
                    value: appearance.visualizer
                ) { value in
                    engine.setAppearance { $0.visualizer = value }
                }
            }

            SettingsSection(title: "Spectrum") {
                SettingsToggleRow(
                    title: "Show spectrum",
                    detail: "Display live frequency bars in the player",
                    value: appearance.spectrum
                ) { value in
                    engine.setAppearance { $0.spectrum = value }
                }
                if appearance.spectrum {
                    SettingsDivider()
                    SettingsToggleRow(
                        title: "Show peak caps",
                        detail: "Keep a marker at the highest point of each bar",
                        value: appearance.peakCaps
                    ) { value in
                        engine.setAppearance { $0.peakCaps = value }
                    }
                    SettingsDivider()
                    SettingsToggleRow(
                        title: "Transient emphasis",
                        detail: "Only react to sudden jumps in volume instead of following it smoothly",
                        value: appearance.emphasizeBeats
                    ) { value in
                        engine.setAppearance { $0.emphasizeBeats = value }
                    }
                    SettingsDivider()
                    detailRow(appearance)
                }
            }
        }
    }

    private func detailRow(_ appearance: AppearanceInfo) -> some View {
        let options = engine.core.fftOptions()
        let parts = { (size: UInt32) -> [String] in
            let label = options.first { $0.size == size }?.label ?? "\(size)"
            return label.replacingOccurrences(of: ")", with: "").components(separatedBy: " (")
        }
        return SettingsControlRow(
            title: "Spectrum detail",
            detail: "FFT size. Larger shows more bass detail but reacts slower"
        ) {
            SettingsMenu(
                options: options.map(\.size),
                selected: appearance.fftSize,
                label: { parts($0)[0] },
                detail: { parts($0).count > 1 ? parts($0)[1].capitalized : nil }
            ) { size in
                engine.setAppearance { $0.fftSize = size }
            }
        }
    }
}
