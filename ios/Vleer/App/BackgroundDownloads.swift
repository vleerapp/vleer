import BackgroundTasks
import UIKit
import VleerKit

@MainActor
final class BackgroundDownloads {
    static let shared = BackgroundDownloads()

    private let identifier = "\(Bundle.main.bundleIdentifier ?? "app.vleerapp.vleer").downloads"
    private var core: VleerCore?
    private var registered = false
    private var scheduled = false

    func register(core: VleerCore) {
        self.core = core
        guard !registered else { return }
        registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
            guard let task = task as? BGContinuedProcessingTask else { return }
            MainActor.assumeIsolated {
                BackgroundDownloads.shared.run(task)
            }
        }
    }

    func submit() {
        guard registered, !scheduled, UIApplication.shared.applicationState == .active else { return }
        let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: "Downloading", subtitle: "Preparing")
        scheduled = (try? BGTaskScheduler.shared.submit(request)) != nil
    }

    private func run(_ task: BGContinuedProcessingTask) {
        guard let core else {
            scheduled = false
            task.setTaskCompleted(success: false)
            return
        }
        let monitor = Task {
            var total = 0
            while !Task.isCancelled {
                let activity = await Task.detached { core.downloadActivity() }.value
                let pending = activity.pending.count
                if pending == 0 { break }
                total = max(total, pending)
                let done = total - pending
                task.progress.totalUnitCount = Int64(total) * 1000
                task.progress.completedUnitCount = Int64(done) * 1000 + Int64(min(max(activity.ratio, 0), 1) * 999)
                task.updateTitle("Downloading", subtitle: "\(done + 1) of \(total)")
                try? await Task.sleep(for: .milliseconds(500))
            }
            scheduled = false
            task.setTaskCompleted(success: !Task.isCancelled)
        }
        task.expirationHandler = {
            monitor.cancel()
        }
    }
}
