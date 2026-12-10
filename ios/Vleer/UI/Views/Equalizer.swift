import SwiftUI
import VleerKit

struct EqualizerView: View {
    @Environment(Engine.self) private var engine
    @State private var enabled = false
    @State private var frequencies: [Double] = []
    @State private var gains: [Double] = []
    @State private var qValues: [Double] = []
    @State private var loaded = false

    private let freqWidth: CGFloat = 64
    private let gainWidth: CGFloat = 60
    private let qWidth: CGFloat = 56
    private let rowHeight: CGFloat = 36

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                RootTitle(title: "Equalizer")
                    .padding(.top, Theme.gapSmall)
                SettingsGroup {
                    HStack {
                        Text("Enabled").font(Theme.body).foregroundStyle(Theme.text)
                        Spacer()
                        Toggle("Enabled", isOn: $enabled)
                            .labelsHidden()
                            .tint(Theme.accent)
                    }
                    .padding(.horizontal, Theme.gap)
                    .padding(.vertical, 12)
                }

                bands

                DesktopButton(title: "Reset", icon: "eraser") {
                    gains = Array(repeating: 0, count: gains.count)
                }
            }
            .padding(.horizontal, Theme.margin)
        }
        .scrollDismissesKeyboard(.interactively)
        .screenBackground()
        .pageTitle("Equalizer")
        .onAppear(perform: load)
        .onChange(of: enabled) { _, _ in commit() }
        .onChange(of: gains) { _, _ in commit() }
        .onChange(of: frequencies) { _, _ in commit() }
        .onChange(of: qValues) { _, _ in commit() }
    }

    private var bands: some View {
        bandRows
            .padding(Theme.gap)
            .background(Theme.element)
    }

    private var bandRows: some View {
        VStack(spacing: Theme.gapSmall) {
            HStack(spacing: Theme.gapSmall) {
                header("Freq").frame(width: freqWidth)
                header("Gain").frame(maxWidth: .infinity)
                header("dB").frame(width: gainWidth)
                header("Q").frame(width: qWidth)
            }
            ForEach(gains.indices, id: \.self) { index in
                HStack(spacing: Theme.gapSmall) {
                    NumberField(value: $frequencies[index], range: 20...20000, decimals: 0)
                        .frame(width: freqWidth, height: rowHeight)
                    DashedSlider(
                        value: Binding(
                            get: { (gains[index] + 12) / 24 },
                            set: { gains[index] = (($0 * 24 - 12) * 10).rounded() / 10 }
                        )
                    )
                    .frame(height: rowHeight)
                    NumberField(value: $gains[index], range: -12...12, decimals: 1)
                        .frame(width: gainWidth, height: rowHeight)
                    NumberField(value: $qValues[index], range: 0.2...12, decimals: 2)
                        .frame(width: qWidth, height: rowHeight)
                }
            }
        }
    }

    private func header(_ title: String) -> some View {
        Text(title)
            .font(Theme.caption)
            .foregroundStyle(Theme.textSecondary)
    }

    private func load() {
        guard !loaded else { return }
        let info = engine.core.equalizer()
        enabled = info.enabled
        frequencies = info.frequencies.map(Double.init)
        gains = info.gains.map(Double.init)
        qValues = info.qValues.map(Double.init)
        loaded = true
    }

    private func commit() {
        guard loaded else { return }
        engine.core.setEqualizer(
            enabled: enabled,
            frequencies: frequencies.map { Int32($0.rounded()) },
            gains: gains.map(Float.init),
            qValues: qValues.map(Float.init)
        )
        engine.player.applyEqualizer()
    }
}
