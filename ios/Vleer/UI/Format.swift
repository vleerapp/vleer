import SwiftUI
import UIKit
import VleerKit

func formatDuration(milliseconds: Int32) -> String {
    formatSeconds(Double(milliseconds) / 1000)
}

func formatSeconds(_ value: Double) -> String {
    let total = max(0, Int(value.rounded()))
    return String(format: "%d:%02d", total / 60, total % 60)
}

func formatTotalDuration(milliseconds: Int) -> String {
    let total = max(0, milliseconds / 1000)
    let hours = total / 3600
    let minutes = (total % 3600) / 60
    let seconds = total % 60
    if hours > 0 {
        return "\(hours)h \(minutes)m"
    }
    return "\(minutes)m \(seconds)s"
}

func errorText(_ error: Error) -> String {
    if case VleerError.Failed(let message) = error {
        return message
    }
    return error.localizedDescription
}
