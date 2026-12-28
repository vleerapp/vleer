import SwiftUI
import VleerKit

extension EdgeInsets {
    static let row = EdgeInsets(top: Theme.rowPadding, leading: Theme.margin, bottom: Theme.rowPadding, trailing: Theme.margin)
}

extension View {
    func rootBar(_ title: String) -> some View {
        self
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .principal) {
                    Text(title)
                        .opacity(0)
                        .accessibilityHidden(true)
                }
                .sharedBackgroundVisibility(.hidden)
            }
    }

    func tabRoot(_ title: String, tab: AppTab, rest: CGFloat = 0, follows: Bool = true) -> some View {
        self
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar(removing: .title)
            .scrollEdgeEffectStyle(.soft, for: .top)
            .modifier(EdgeFade(rest: rest))
            .background(TabRootAnchor(tab: tab, rest: rest, follows: follows))
    }

    func rootTitle(_ title: String) -> some View {
        self
            .rootBar(title)
            .ignoresSafeArea(.container, edges: .top)
            .contentMargins(.top, TitleMetrics.safeTop, for: .scrollContent)
            .scrollEdgeEffectHidden(true, for: .top)
    }

    func listRow() -> some View {
        self
            .listRowBackground(Theme.background)
            .listRowSeparator(.hidden)
            .listRowInsets(.row)
    }

    func barRow(bottom: CGFloat = Theme.gapSmall) -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: bottom, trailing: Theme.margin))
    }

    func titleRow() -> some View {
        self
            .listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
            .listRowInsets(EdgeInsets(top: Theme.gapSmall, leading: Theme.margin, bottom: Theme.gapSmall, trailing: Theme.margin))
    }

    func linkRow() -> some View {
        self
            .navigationLinkIndicatorVisibility(.hidden)
            .listRow()
    }
}

struct EdgeFade: ViewModifier {
    let rest: CGFloat
    @State private var hidden = true

    func body(content: Content) -> some View {
        content
            .scrollEdgeEffectHidden(hidden, for: .top)
            .onScrollGeometryChange(for: Bool.self) { geometry in
                geometry.contentOffset.y + geometry.contentInsets.top - rest < 8
            } action: { _, value in
                withAnimation(.easeOut(duration: 0.25)) {
                    hidden = value
                }
            }
    }
}

private struct TabRootAnchor: View {
    @Environment(Engine.self) private var engine
    let tab: AppTab
    let rest: CGFloat
    let follows: Bool

    var body: some View {
        TabRootBridge(
            state: TabRootView.State(
                atRoot: engine.paths[tab]?.isEmpty ?? true,
                rest: rest,
                follows: follows
            )
        ) { [engine, tab] shown in
            if shown {
                engine.barItemsShown.insert(tab)
            } else {
                engine.barItemsShown.remove(tab)
            }
        }
        .frame(width: 0, height: 0)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

private struct TabRootBridge: UIViewRepresentable {
    let state: TabRootView.State
    let report: (Bool) -> Void

    func makeUIView(context: Context) -> TabRootView {
        TabRootView()
    }

    func updateUIView(_ view: TabRootView, context: Context) {
        view.report = report
        view.state = state
    }
}

final class TabRootView: UIView {
    struct State: Equatable {
        var atRoot = true
        var rest: CGFloat = 0
        var follows = true
    }

    var report: ((Bool) -> Void)?
    var state = State() {
        didSet {
            if state != oldValue { apply() }
        }
    }

    private weak var scroll: UIScrollView?
    private var observation: NSKeyValueObservation?
    private var detached: [(view: UIView, interaction: UIInteraction)] = []
    private var waiting = false
    private var reported: Bool?

    override func didMoveToWindow() {
        super.didMoveToWindow()
        apply()
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        apply()
    }

    private var page: UIViewController? {
        var responder: UIResponder? = self
        while let next = responder?.next {
            if let controller = next as? UIViewController, controller.parent is UINavigationController {
                return controller
            }
            responder = next
        }
        return nil
    }

    private func apply() {
        guard let page, let navigation = page.navigationController else { return }
        let bar = navigation.navigationBar
        if !bar.subviews.contains(where: { $0 is BarSizeWatcher }) {
            let watcher = BarSizeWatcher(frame: bar.bounds)
            watcher.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            watcher.isUserInteractionEnabled = false
            watcher.onLayout = { [weak self] in self?.apply() }
            bar.insertSubview(watcher, at: 0)
        }
        let inset = -bar.bounds.height
        if page.additionalSafeAreaInsets.top != inset {
            page.additionalSafeAreaInsets.top = inset
        }
        let content = page.contentScrollView(for: .top)
        if scroll !== content {
            scroll = content
            observation = content?.observe(\.contentOffset) { [weak self] _, _ in
                MainActor.assumeIsolated { self?.follow() }
            }
        }
        follow()
    }

    private func follow() {
        guard window != nil, let page, let navigation = page.navigationController else { return }
        let bar = navigation.navigationBar
        var shown = state.atRoot && navigation.topViewController === page
        if shown, let coordinator = navigation.transitionCoordinator {
            shown = false
            if !waiting {
                waiting = true
                coordinator.animate(alongsideTransition: nil) { [weak self] _ in
                    self?.waiting = false
                    self?.follow()
                }
            }
        }
        var offset: CGFloat = 0
        if state.follows, let scroll {
            offset = scroll.contentOffset.y + scroll.adjustedContentInset.top - state.rest
        }
        let transform = CGAffineTransform(translationX: 0, y: shown ? -offset : 0)
        let alpha: CGFloat = shown || state.atRoot ? (offset > 1 ? 0 : 1) : 1
        for view in bar.subviews where !(view is BarSizeWatcher) {
            if view.transform != transform {
                view.transform = transform
            }
            if shown, view.mask == nil {
                let mask = UIView()
                mask.backgroundColor = .clear
                view.mask = mask
            } else if !shown, view.mask != nil {
                view.mask = nil
            }
            if view.isUserInteractionEnabled == shown {
                view.isUserInteractionEnabled = !shown
            }
            if view.alpha != alpha {
                UIView.animate(withDuration: shown ? 0 : 0.3, delay: 0, options: [.beginFromCurrentState, .curveEaseOut]) {
                    view.alpha = alpha
                }
            }
        }
        detachPockets(state.atRoot && navigation.topViewController === page, from: bar)
        if reported != !shown {
            reported = !shown
            let report = report
            DispatchQueue.main.async { report?(!shown) }
        }
    }

    private func detachPockets(_ detach: Bool, from bar: UINavigationBar) {
        guard detach else {
            for entry in detached where entry.view.window != nil {
                entry.view.addInteraction(entry.interaction)
            }
            detached.removeAll()
            return
        }
        var stack: [UIView] = [bar]
        while let view = stack.popLast() {
            for interaction in view.interactions where Self.pocketTypes.contains(String(describing: type(of: interaction))) {
                view.removeInteraction(interaction)
                detached.append((view, interaction))
            }
            stack.append(contentsOf: view.subviews)
        }
    }

    private static let pocketTypes: Set<String> = ["_UIScrollPocketInteraction", "_UIScrollPocketBarInteraction"]
}

private final class BarSizeWatcher: UIView {
    var onLayout: (() -> Void)?

    override func layoutSubviews() {
        super.layoutSubviews()
        onLayout?()
    }
}
