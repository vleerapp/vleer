import SwiftUI
import VleerKit

struct SettingsGroup<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0) {
            content()
        }
        .frame(maxWidth: .infinity)
        .background(Theme.element)
        .clipShape(Theme.panelShape)
    }
}

struct SettingsDivider: View {
    var inset = Theme.gap + Theme.icon + Theme.gap

    var body: some View {
        Rectangle()
            .fill(Theme.elementHover)
            .frame(height: 1)
            .padding(.leading, inset)
    }
}

struct SettingsRowStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(configuration.isPressed ? Theme.elementHover : Color.clear)
    }
}

struct SettingsRow: View {
    var icon: String?
    let title: String
    var subtitle: String?
    var color: Color = Theme.text
    var badges: SourceBadges?

    var body: some View {
        HStack(spacing: Theme.gap) {
            if let icon {
                DIcon(name: icon, color: color)
            }
            VStack(alignment: .leading, spacing: badges == nil ? 2 : 4) {
                if let badges {
                    ZStack(alignment: .leading) {
                        Text(" ")
                            .font(Theme.body)
                            .hidden()
                        SourceBadgeRow(sources: badges, large: true)
                    }
                } else {
                    Text(title)
                        .font(Theme.body)
                        .foregroundStyle(color)
                        .lineLimit(1)
                }
                if let subtitle, !subtitle.isEmpty {
                    Text(subtitle)
                        .font(Theme.subtext)
                        .foregroundStyle(badges == nil || color == Theme.text ? Theme.textSecondary : color)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: Theme.gapSmall)
            DIcon(name: "arrow-right", color: Theme.textMuted)
        }
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, 12)
        .frame(minHeight: 56)
        .contentShape(Rectangle())
    }
}

struct SettingsValueRow: View {
    let title: String
    let value: String

    var body: some View {
        HStack(spacing: Theme.gap) {
            Text(title)
                .font(Theme.body)
                .foregroundStyle(Theme.text)
            Spacer(minLength: Theme.gapSmall)
            Text(value)
                .font(Theme.subtext)
                .foregroundStyle(Theme.textSecondary)
                .lineLimit(1)
        }
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, 12)
        .frame(minHeight: 48)
    }
}

struct SettingsPage<Content: View>: View {
    let title: String
    var root = false
    @ViewBuilder let content: () -> Content

    var body: some View {
        let page = ScrollView {
            VStack(alignment: .leading, spacing: Theme.gap) {
                RootTitle(title: title)
                    .padding(.top, root ? Theme.margin : Theme.gapSmall)
                content()
            }
            .padding(.horizontal, Theme.margin)
        }
        .scrollDismissesKeyboard(.interactively)
        .screenBackground()

        if root {
            page.rootTitle(title)
        } else {
            page.pageTitle(title)
        }
    }
}

struct SettingsSection<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: Theme.gap) {
            Text(title)
                .font(Theme.subtextStrong)
                .foregroundStyle(Theme.text)
                .frame(maxWidth: .infinity, alignment: .leading)
            SettingsGroup(content: content)
        }
    }
}

struct SettingsControlRow<Control: View>: View {
    let title: String
    var detail: String?
    var badges: SourceBadges?
    @ViewBuilder let control: () -> Control

    var body: some View {
        HStack(spacing: Theme.gap) {
            VStack(alignment: .leading, spacing: Theme.gapSmall) {
                if let badges {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: Theme.gapSmall) {
                            name
                            SourceBadgeRow(sources: badges)
                        }
                        VStack(alignment: .leading, spacing: 4) {
                            name
                            SourceBadgeRow(sources: badges)
                        }
                    }
                } else {
                    name
                }
                if let detail, !detail.isEmpty {
                    Text(detail)
                        .font(Theme.subtext)
                        .foregroundStyle(Theme.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            control()
        }
        .padding(.horizontal, Theme.gap)
        .padding(.vertical, Theme.gap)
        .frame(minHeight: 64)
    }

    private var name: some View {
        Text(title)
            .font(Theme.body)
            .foregroundStyle(Theme.text)
    }
}

struct SettingsToggleRow: View {
    let title: String
    var detail: String?
    let value: Bool
    let onChange: (Bool) -> Void

    var body: some View {
        SettingsControlRow(title: title, detail: detail) {
            Toggle(title, isOn: Binding(get: { value }, set: onChange))
                .labelsHidden()
                .tint(Theme.accent)
        }
    }
}

struct SettingsMenu<Value: Hashable>: View {
    let options: [Value]
    let selected: Value
    let label: (Value) -> String
    var detail: (Value) -> String? = { _ in nil }
    let onSelect: (Value) -> Void

    var body: some View {
        Menu {
            ForEach(options, id: \.self) { option in
                Button {
                    onSelect(option)
                } label: {
                    Text(label(option))
                    if let detail = detail(option) {
                        Text(detail)
                    }
                    Image(uiImage: MenuLabel.image(option == selected ? "check" : "blank", color: Theme.text))
                }
            }
        } label: {
            HStack(spacing: Theme.gapSmall) {
                Text(label(selected))
                    .font(Theme.body)
                    .foregroundStyle(Theme.textSecondary)
                    .lineLimit(1)
                    .fixedSize()
                DIcon(name: "chevron-down", color: Theme.textSecondary, size: 16)
            }
            .frame(height: Theme.buttonLabel)
        }
        .buttonStyle(.glass)
        .buttonBorderShape(.capsule)
    }
}

struct SettingsTextButton: View {
    let title: String
    var color = Theme.text
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(Theme.body)
                .foregroundStyle(color)
                .frame(height: Theme.buttonLabel)
        }
        .buttonStyle(.glass)
        .buttonBorderShape(.capsule)
    }
}

struct SettingsIconLabel: View {
    let icon: String
    var color = Theme.textSecondary

    var body: some View {
        DIcon(name: icon, color: color, size: 18)
            .frame(width: Theme.buttonLabel, height: Theme.buttonLabel)
    }
}

struct SettingsField: View {
    let title: String
    var detail: String?
    var prompt = ""
    @Binding var text: String
    var keyboard: UIKeyboardType = .default
    var secure = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 16) {
                Text(title)
                    .font(Theme.body)
                    .foregroundStyle(Theme.text)
                    .layoutPriority(1)
                Group {
                    if secure {
                        SecureField(prompt, text: $text)
                    } else {
                        TextField(prompt, text: $text)
                            .keyboardType(keyboard)
                    }
                }
                .font(Theme.body)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.trailing)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
            }
            .padding(.horizontal, 20)
            .frame(minHeight: 52)
            .background(Color(.secondarySystemGroupedBackground), in: Theme.panelShape)
            if let detail {
                Text(detail)
                    .font(Theme.subtext)
                    .foregroundStyle(Theme.textSecondary)
                    .padding(.horizontal, 20)
            }
        }
    }
}
