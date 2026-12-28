import SwiftUI
import VleerKit

struct NumberField: View {
    @Binding var value: Double
    let range: ClosedRange<Double>
    let decimals: Int

    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField("", text: $text)
            .font(Theme.subtext)
            .foregroundStyle(Theme.textSecondary)
            .multilineTextAlignment(.center)
            .keyboardType(.numbersAndPunctuation)
            .focused($focused)
            .onSubmit(commit)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(Theme.elementHover, in: Capsule())
            .onAppear { text = format(value) }
            .onChange(of: value) { _, newValue in
                if !focused {
                    text = format(newValue)
                }
            }
            .onChange(of: focused) { _, isFocused in
                if !isFocused {
                    commit()
                }
            }
    }

    private func commit() {
        let parsed = Double(text.replacingOccurrences(of: ",", with: ".")) ?? value
        value = max(range.lowerBound, min(range.upperBound, parsed))
        text = format(value)
    }

    private func format(_ number: Double) -> String {
        String(format: "%.\(decimals)f", number)
    }
}
