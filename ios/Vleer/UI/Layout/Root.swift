import SwiftUI
import VleerKit

enum AppTab: Hashable {
    case home
    case library
    case playlists
    case search
}

struct RootView: View {
    @Environment(Engine.self) private var engine

    var body: some View {
        ZStack {
            tabs
            if engine.playerMounted {
                PlayerOverlay()
                    .id(engine.playerSession)
                    .transition(.identity)
            }
        }
        .playlistPrompt()
        .coverPicker()
        .alert(
            engine.core.unavailableMessage(),
            isPresented: Binding(get: { engine.showsUnavailable }, set: { engine.showsUnavailable = $0 })
        ) {
            Button("OK", role: .cancel) {}
        }
    }

    private func tabLabel(_ title: String, _ icon: String) -> some View {
        Label {
            Text(title).font(Theme.subtext)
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
            Tab(value: AppTab.playlists) {
                PlaylistsView()
            } label: {
                tabLabel("Playlists", "playlist")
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
