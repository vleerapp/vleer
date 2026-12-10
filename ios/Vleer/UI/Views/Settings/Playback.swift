import SwiftUI
import VleerKit

struct PlaybackView: View {
    var body: some View {
        SettingsPage(title: "Playback") {
            SettingsSection(title: "Quality") {
                QualityPicker(
                    kind: .stream,
                    title: "Streaming quality",
                    detail: "Sound quality when playing songs from a server. Songs that are already smaller stay as they are"
                )
                SettingsDivider()
                QualityPicker(
                    kind: .download,
                    title: "Download quality",
                    detail: "Sound quality of downloaded songs. Songs you download stay available offline"
                )
            }
        }
    }
}

struct QualityPicker: View {
    @Environment(Engine.self) private var engine
    let kind: QualityKind
    let title: String
    let detail: String

    @State private var quality: QualityInfo?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            SettingsControlRow(title: title, detail: detail) {}
            if let quality {
                HStack(spacing: Theme.gapSmall) {
                    SettingsMenu(
                        options: engine.core.qualityFormats(),
                        selected: quality.format,
                        label: { $0 == "original" ? "Original" : $0.uppercased() }
                    ) { format in
                        save(QualityInfo(format: format, bitrate: quality.bitrate))
                    }
                    if quality.format != "original" {
                        SettingsMenu(
                            options: engine.core.qualityBitrates(),
                            selected: quality.bitrate,
                            label: { "\($0) kbps" }
                        ) { bitrate in
                            save(QualityInfo(format: quality.format, bitrate: bitrate))
                        }
                    }
                }
                .padding(.horizontal, Theme.gap)
                .padding(.bottom, 12)
            }
        }
        .onAppear { quality = engine.core.quality(kind: kind) }
    }

    private func save(_ value: QualityInfo) {
        quality = value
        engine.core.setQuality(kind: kind, quality: value)
    }
}
