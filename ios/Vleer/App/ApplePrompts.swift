import Foundation
import UIKit
import VleerKit

final class ApplePrompts: ApplePrompter, @unchecked Sendable {
    static let shared = ApplePrompts()

    private final class Reply: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: String?
        private var presented: UIAlertController?
        let signal = DispatchSemaphore(value: 0)

        var value: String? {
            lock.lock()
            defer { lock.unlock() }
            return stored
        }

        var alert: UIAlertController? {
            get {
                lock.lock()
                defer { lock.unlock() }
                return presented
            }
            set {
                lock.lock()
                presented = newValue
                lock.unlock()
            }
        }

        func finish(_ value: String?) {
            lock.lock()
            stored = value
            lock.unlock()
            signal.signal()
        }
    }

    func verificationCode(title: String, message: String) -> String? {
        ask { reply in
            let alert = UIAlertController(
                title: title.isEmpty ? "Verification code" : title,
                message: message.isEmpty
                    ? "Enter the 6-digit code from your Apple device or text message."
                    : message,
                preferredStyle: .alert
            )
            let cancel = UIAlertAction(title: "Cancel", style: .cancel) { _ in reply.finish(nil) }
            let proceed = UIAlertAction(title: "Continue", style: .default) { _ in
                reply.finish(alert.textFields?.first?.text)
            }
            proceed.isEnabled = false
            alert.addAction(cancel)
            alert.addAction(proceed)
            alert.preferredAction = proceed
            alert.addTextField { field in
                field.keyboardType = .numberPad
                field.textContentType = .oneTimeCode
                field.placeholder = "000000"
                field.addAction(
                    UIAction { _ in
                        let digits = String((field.text ?? "").filter(\.isNumber).prefix(6))
                        if field.text != digits { field.text = digits }
                        proceed.isEnabled = digits.count == 6
                    },
                    for: .editingChanged
                )
            }
            return alert
        }
    }

    func choose(title: String, message: String, buttons: [String]) -> UInt32? {
        let labels = buttons.isEmpty ? ["OK"] : buttons
        return ask { reply in
            let alert = UIAlertController(title: title, message: message, preferredStyle: .alert)
            for (index, label) in labels.enumerated() {
                alert.addAction(UIAlertAction(title: label, style: .default) { _ in reply.finish(String(index)) })
            }
            return alert
        }.flatMap { UInt32($0) }
    }

    private func ask(_ build: @escaping @MainActor (Reply) -> UIAlertController) -> String? {
        if Thread.isMainThread { return nil }
        let reply = Reply()
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                let alert = build(reply)
                reply.alert = alert
                guard let top = Self.topController() else {
                    reply.finish(nil)
                    return
                }
                top.present(alert, animated: true)
            }
        }
        let answered = reply.signal.wait(timeout: .now() + 300) == .success
        if !answered {
            DispatchQueue.main.async { reply.alert?.dismiss(animated: true) }
        }
        return reply.value
    }

    @MainActor
    private static func topController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes
            .filter { $0.activationState == .foregroundActive }
            .flatMap(\.windows)
            .first(where: \.isKeyWindow)
            ?? scenes.flatMap(\.windows).first(where: \.isKeyWindow)
        var controller = window?.rootViewController
        while let next = controller?.presentedViewController, !next.isBeingDismissed {
            controller = next
        }
        return controller
    }
}
