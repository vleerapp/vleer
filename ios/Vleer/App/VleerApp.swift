import SwiftUI
import VleerKit

@main
struct VleerApp: App {
    @Environment(\.scenePhase) private var scenePhase
    @State private var launch: Launch

    init() {
        Theme.configureAppearance()
        _launch = State(initialValue: Launch.start())
    }

    var body: some Scene {
        WindowGroup {
            switch launch {
            case .ready(let engine):
                Group {
                    if engine.needsSetup {
                        SetupView()
                    } else {
                        RootView()
                    }
                }
                    .environment(engine)
                    .preferredColorScheme(.dark)
                    .tint(Theme.accent)
                    .onChange(of: scenePhase) { old, phase in
                        if old == .background && phase != .background {
                            engine.enterForeground()
                        }
                    }
            case .failed(let message):
                StartupFailureView(message: message)
                    .preferredColorScheme(.dark)
            }
        }
    }
}

enum Launch {
    case ready(Engine)
    case failed(String)

    @MainActor
    static func start() -> Launch {
        do {
            return .ready(try Engine())
        } catch {
            return .failed(error.localizedDescription)
        }
    }
}

struct StartupFailureView: View {
    let message: String

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: "exclamationmark.triangle")
                .font(.largeTitle)
                .foregroundStyle(Theme.warning)
            Text("Vleer could not start")
                .font(Theme.sectionTitle)
            Text(message)
                .font(Theme.subtext)
                .foregroundStyle(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Theme.background)
    }
}
