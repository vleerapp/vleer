import SwiftUI
import UIKit

enum Theme {
    static let background = Color(hex: 0x121212)
    static let element = Color(hex: 0x1A1A1A)
    static let elementHover = Color(hex: 0x242424)
    static let border = Color(hex: 0x535353)
    static let accent = Color(hex: 0xA058FF)
    static let accentPressed = Color(hex: 0x7F1FFF)
    static let text = Color(hex: 0xE6E6E6)
    static let textSecondary = Color(hex: 0xABABAB)
    static let textMuted = Color(hex: 0x303030)
    static let destructive = Color(hex: 0xFF5858)
    static let warning = Color(hex: 0xFFAA2A)

    static let largeTitle = Font(mono("FeatureMono-Bold", 34, .largeTitle))
    static let title = Font(mono("FeatureMono-Bold", 24, .title2))
    static let titleRegular = Font(mono("FeatureMono-Regular", 24, .title2))
    static let heading = Font(mono("FeatureMono-Medium", 20, .title3))
    static let body = Font(mono("FeatureMono-Regular", 17, .body))
    static let bodyMedium = Font(mono("FeatureMono-Medium", 17, .body))
    static let secondary = Font(mono("FeatureMono-Regular", 15, .subheadline))
    static let caption = Font(mono("FeatureMono-Regular", 13, .caption1))
    static let mini = Font(mono("FeatureMono-Medium", 12, .caption2))
    static let itemTitle = Font(mono("FeatureMono-Bold", 17, .body))
    static let itemSubtitle = Font(mono("FeatureMono-Medium", 15, .subheadline))
    static let itemCaption = Font(mono("FeatureMono-Medium", 13, .caption1))
    static let playerTitle = Font(mono("FeatureMono-Bold", 20, .title3))
    static let playerSubtitle = Font(mono("FeatureMono-Medium", 17, .body))

    static let margin: CGFloat = 20
    static let ease = Animation.timingCurve(0.22, 1, 0.36, 1, duration: 0.5)
    static let playerMargin: CGFloat = 32
    static let bottomClearance: CGFloat = 16
    static let controlHeight: CGFloat = 48
    static let controlLabel: CGFloat = 35
    static let gridColumns = [GridItem(.adaptive(minimum: 150), spacing: 16, alignment: .top)]
    static let gap: CGFloat = 16
    static let gapSmall: CGFloat = 8
    static let section: CGFloat = 32
    static let rowArt: CGFloat = 52
    static let icon: CGFloat = 24

    static func mono(_ name: String, _ size: CGFloat, _ style: UIFont.TextStyle) -> UIFont {
        let features: [[UIFontDescriptor.FeatureKey: Int]] = [
            [.type: kLigaturesType, .selector: kCommonLigaturesOffSelector],
            [.type: kLigaturesType, .selector: kRareLigaturesOffSelector],
            [.type: kContextualAlternatesType, .selector: kContextualAlternatesOffSelector],
        ]
        let openType: [[UIFontDescriptor.FeatureKey: Any]] = [
            [UIFontDescriptor.FeatureKey(rawValue: kCTFontOpenTypeFeatureTag as String): "liga", UIFontDescriptor.FeatureKey(rawValue: kCTFontOpenTypeFeatureValue as String): 0],
            [UIFontDescriptor.FeatureKey(rawValue: kCTFontOpenTypeFeatureTag as String): "calt", UIFontDescriptor.FeatureKey(rawValue: kCTFontOpenTypeFeatureValue as String): 0],
        ]
        let base = UIFontDescriptor(fontAttributes: [.name: name, .size: size])
        let descriptor = base.addingAttributes([
            .featureSettings: features + openType.map { $0 as [UIFontDescriptor.FeatureKey: Any] as Any }
        ])
        let font = UIFont(descriptor: descriptor, size: size)
        return UIFontMetrics(forTextStyle: style).scaledFont(for: font)
    }

    static func configureAppearance() {
        let primary = UIColor(text)
        let navigation = UINavigationBar.appearance()
        navigation.largeTitleTextAttributes = [
            .font: mono("FeatureMono-Bold", 34, .largeTitle),
            .foregroundColor: primary,
        ]
        navigation.titleTextAttributes = [
            .font: mono("FeatureMono-Bold", 17, .headline),
            .foregroundColor: primary,
        ]
        UIBarButtonItem.appearance().setTitleTextAttributes(
            [.font: mono("FeatureMono-Regular", 17, .body)],
            for: .normal
        )
        let tabLabel: [NSAttributedString.Key: Any] = [.font: mono("FeatureMono-Regular", 11, .caption2)]
        let tabAppearance = UITabBarAppearance()
        tabAppearance.configureWithDefaultBackground()
        for item in [tabAppearance.stackedLayoutAppearance, tabAppearance.inlineLayoutAppearance, tabAppearance.compactInlineLayoutAppearance] {
            for state in [item.normal, item.selected, item.disabled, item.focused] {
                state.titleTextAttributes = tabLabel
            }
        }
        UITabBar.appearance().standardAppearance = tabAppearance
        UITabBar.appearance().scrollEdgeAppearance = tabAppearance
        for state in [UIControl.State.normal, .selected, .highlighted, .focused] {
            UITabBarItem.appearance().setTitleTextAttributes(tabLabel, for: state)
        }
        UISearchTextField.appearance().defaultTextAttributes = [
            .font: mono("FeatureMono-Regular", 17, .body),
            .foregroundColor: primary,
        ]
    }
}

extension Color {
    init(hex: UInt32) {
        self.init(
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255
        )
    }
}

extension View {
    func screenBackground() -> some View {
        self
            .contentMargins(.bottom, Theme.bottomClearance, for: .scrollContent)
            .background(Theme.background.ignoresSafeArea())
    }
}

func formatDuration(milliseconds: Int32) -> String {
    formatSeconds(Double(milliseconds) / 1000)
}

func formatSeconds(_ value: Double) -> String {
    let total = max(0, Int(value.rounded()))
    return String(format: "%d:%02d", total / 60, total % 60)
}
