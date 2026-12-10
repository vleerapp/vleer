import SwiftUI
import VleerKit

enum AppTab: Hashable {
    case home
    case library
    case settings
    case search
}

struct RootView: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        ZStack {
            tabs
            if engine.playerMounted {
                PlayerOverlay()
                    .transition(.identity)
            }
        }
    }

    private func tabLabel(_ title: String, _ icon: String) -> some View {
        Label {
            Text(title).font(Theme.caption)
        } icon: {
            Image(icon)
        }
    }

    private var tabs: some View {
        TabView(
            selection: Binding(
                get: { engine.selectedTab },
                set: { selected in
                    if selected == engine.selectedTab && selected == .search {
                        engine.requestSearchFocus()
                    }
                    engine.selectedTab = selected
                }
            )
        ) {
            Tab(value: AppTab.home) {
                HomeView()
            } label: {
                tabLabel("Home", "home")
            }
            Tab(value: AppTab.library) {
                LibraryView()
            } label: {
                tabLabel("Library", "library")
            }
            Tab(value: AppTab.settings) {
                SettingsView()
            } label: {
                tabLabel("Settings", "settings")
            }
            Tab(value: AppTab.search, role: .search) {
                SearchView()
            } label: {
                tabLabel("Search", "search")
            }
        }
        .tabBarMinimizeBehavior(.onScrollDown)
        .tabViewBottomAccessory(isEnabled: !engine.accessoryHidden) {
            MiniPlayer()
        }
        .background(Theme.background)
    }
}

struct MiniPlayer: View {
    @Environment(Engine.self) private var engine
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement

    var body: some View {
        let player = engine.player
        HStack(spacing: 0) {
            Button {
                engine.accessoryHidden = true
                engine.playerMounted = true
            } label: {
                HStack(spacing: placement == .inline ? 8 : 12) {
                    CoverView(imageId: player.current?.imageId, size: placement == .inline ? 28 : 36)
                        .onGeometryChange(for: CGRect.self) { proxy in
                            proxy.frame(in: .global)
                        } action: { frame in
                            engine.miniCoverFrame = frame
                        }
                    VStack(alignment: .leading, spacing: 0) {
                        Text(player.current?.title ?? "Not Playing")
                            .font(Theme.itemTitle)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                            .minimumScaleFactor(placement == .inline ? 0.7 : 0.85)
                        Text(player.current?.artist ?? "Artist")
                            .font(Theme.itemCaption)
                            .foregroundStyle(Theme.text)
                            .lineLimit(1)
                            .minimumScaleFactor(placement == .inline ? 0.7 : 0.85)
                    }
                    Spacer(minLength: Theme.gapSmall)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Now Playing")
            Button {
                player.togglePlayPause()
            } label: {
                PlayPauseIcon(isPlaying: player.isPlaying, color: Theme.text)
                    .frame(width: placement == .inline ? 32 : 36, height: 40)
            }
            .buttonStyle(.plain)
            .allowsHitTesting(player.current != nil)
            if placement != .inline {
                Button {
                    player.next()
                } label: {
                    DIcon(name: "next", color: Theme.text)
                        .frame(width: 36, height: 40)
                }
                .buttonStyle(.plain)
                .allowsHitTesting(player.current != nil)
            }
        }
        .padding(.leading, Theme.gap)
        .padding(.trailing, placement == .inline ? Theme.gapSmall : Theme.gap)
        .onGeometryChange(for: CGRect.self) { proxy in
            proxy.frame(in: .global)
        } action: { frame in
            engine.miniBarFrame = frame
        }
    }
}
