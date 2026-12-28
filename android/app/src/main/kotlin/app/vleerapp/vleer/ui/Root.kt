package app.vleerapp.vleer.ui

import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.changedToDown
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.unit.IntOffset
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.AnimatedContentTransitionScope
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.LinearEasing
import androidx.activity.BackEventCompat
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.tappableElement
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.navigation.NavBackStackEntry
import androidx.navigation.NavController
import androidx.navigation.NavGraph.Companion.findStartDestination
import androidx.navigation.NavGraphBuilder
import androidx.navigation.NavHostController
import androidx.navigation.compose.NavHost
import androidx.navigation.compose.composable
import androidx.navigation.compose.currentBackStackEntryAsState
import androidx.navigation.compose.navigation
import androidx.navigation.compose.rememberNavController
import app.vleerapp.vleer.R

private data class Tab(val route: String, val title: String, val icon: Int)

private val tabs = listOf(
    Tab("home", "Home", R.drawable.ic_home),
    Tab("library", "Library", R.drawable.ic_library),
    Tab("playlists", "Playlists", R.drawable.ic_playlist),
    Tab("search", "Search", R.drawable.ic_search),
)

val LocalNavigation = staticCompositionLocalOf<NavController> { error("navigation") }

fun NavController.open(vararg parts: String) =
    navigate(parts.joinToString("/") { Uri.encode(it) })

private fun NavBackStackEntry.text(name: String) = arguments?.getString(name).orEmpty()

private val push = tween<IntOffset>(400, easing = Ease)

private fun modal(route: String?) = route == "serverForm" || route == "appleForm" || route == "serverEdit/{id}"

private fun tab(route: String?) = route?.endsWith("/root") == true

private fun AnimatedContentTransitionScope<NavBackStackEntry>.leave() = when {
    modal(targetState.destination.route) -> ExitTransition.KeepUntilTransitionsFinished
    tab(targetState.destination.route) -> fadeOut(tween(150))
    else -> slideOutHorizontally(push) { -it / 3 } + fadeOut(tween(400), 0.5f)
}

private fun AnimatedContentTransitionScope<NavBackStackEntry>.comeBack() = when {
    modal(initialState.destination.route) -> EnterTransition.None
    tab(initialState.destination.route) -> fadeIn(tween(150))
    else -> slideInHorizontally(push) { -it / 3 } + fadeIn(tween(400), 0.5f)
}

private val follow = tween<IntOffset>(300, easing = LinearEasing)

private val dim = tween<Float>(300, easing = LinearEasing)

private fun AnimatedContentTransitionScope<NavBackStackEntry>.swipeIn(edge: Int) = when {
    modal(initialState.destination.route) -> EnterTransition.None
    tab(initialState.destination.route) -> fadeIn(dim)
    else -> slideInHorizontally(follow) { if (edge == BackEventCompat.EDGE_RIGHT) it / 3 else -it / 3 } +
        fadeIn(dim, 0.5f)
}

private fun AnimatedContentTransitionScope<NavBackStackEntry>.swipeOut(edge: Int) = when {
    modal(initialState.destination.route) -> slideOutVertically(follow) { it }
    tab(initialState.destination.route) -> fadeOut(dim)
    else -> slideOutHorizontally(follow) { if (edge == BackEventCompat.EDGE_RIGHT) -it else it }
}

fun NavGraphBuilder.page(route: String, content: @Composable (NavBackStackEntry) -> Unit) = composable(
    route,
    enterTransition = {
        if (modal(route)) slideInVertically(push) { it } else slideInHorizontally(push) { it }
    },
    exitTransition = { leave() },
    popEnterTransition = { comeBack() },
    popExitTransition = {
        if (modal(route)) slideOutVertically(push) { it } else slideOutHorizontally(push) { it }
    },
) { content(it) }

@Composable
fun PageHost(navigation: NavHostController, start: String, builder: NavGraphBuilder.() -> Unit) = NavHost(
    navigation,
    startDestination = start,
    Modifier.fillMaxSize(),
    enterTransition = { fadeIn(tween(150)) },
    exitTransition = { leave() },
    popEnterTransition = { comeBack() },
    popExitTransition = { fadeOut(tween(150)) },
    predictivePopEnterTransition = { swipeIn(it) },
    predictivePopExitTransition = { swipeOut(it) },
    sizeTransform = null,
    builder = builder,
)

@Composable
fun Root() {
    val navigation = rememberNavController()
    val entry by navigation.currentBackStackEntryAsState()
    var current by rememberSaveable { mutableStateOf("home") }
    var playerOpen by rememberSaveable { mutableStateOf(false) }
    var searchRequest by rememberSaveable { mutableIntStateOf(0) }
    var chrome by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    val sheet = remember { mutableStateOf(playerOpen) }
    var miniBar by remember { mutableStateOf(Rect.Zero) }
    var miniCover by remember { mutableStateOf(Rect.Zero) }

    LaunchedEffect(entry) {
        val route = entry?.destination?.route ?: return@LaunchedEffect
        if (route.endsWith("/root")) current = route.removeSuffix("/root")
    }

    CompositionLocalProvider(
        LocalNavigation provides navigation,
        LocalBottomInset provides with(density) { chrome.toDp() },
    ) {
        ApplePromptDialog()
        Box(
            Modifier.fillMaxSize().background(Vleer.background).pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        event.changes.firstOrNull { it.changedToDown() }?.let { Ui.touch = it.position }
                    }
                }
            },
        ) {
            PageHost(navigation, "home") {
                tabs.forEach { tab ->
                    navigation(startDestination = "${tab.route}/root", route = tab.route) {
                        composable("${tab.route}/root") {
                            when (tab.route) {
                                "home" -> Home()
                                "library" -> Library()
                                "playlists" -> Playlists()
                                else -> Search(searchRequest)
                            }
                        }
                    }
                }
                page("section/{name}") { Section(it.text("name")) }
                page("album/{id}") { Album(it.text("id")) }
                page("artist/{id}/{name}") { Artist(it.text("id"), it.text("name")) }
                page("playlist/{id}") { Playlist(it.text("id")) }
                page("genre/{id}/{name}") { Genre(it.text("id"), it.text("name")) }
                page("settings") { Settings() }
                page("settings/{page}") { SettingsDetail(it.text("page")) }
                page("server/{id}") { ServerDetail(it.text("id")) }
                page("serverForm") { ServerForm(null) }
                page("addServer") { ServerForm(null) }
                page("appleForm") { AppleForm(null) }
                page("catalog/{key}") { CatalogPage(it.text("key")) }
                page("serverEdit/{id}") { ServerForm(it.text("id")) }
                page("missing/{folder}") { Missing(it.text("folder")) }
            }
            Box(Modifier.align(Alignment.BottomCenter)) {
                Column(Modifier.matchParentSize()) {
                    Box(Modifier.fillMaxWidth().weight(1f).background(bottomFade()))
                    Box(Modifier.fillMaxWidth().windowInsetsBottomHeight(WindowInsets.tappableElement).background(Vleer.background))
                }
                Column(Modifier.onSizeChanged { chrome = it.height }) {
                    MiniPlayer(
                        Modifier.graphicsLayer { alpha = if (sheet.value) 0f else 1f },
                        { miniBar = it },
                        { miniCover = it },
                    ) { playerOpen = true }
                    NavigationBar(containerColor = Color.Transparent) {
                        tabs.forEach { tab ->
                            val selected = current == tab.route
                            NavigationBarItem(
                                selected = selected,
                                onClick = {
                                    if (selected) {
                                        val popped = navigation.popBackStack("${tab.route}/root", false)
                                        val atRoot = entry?.destination?.route == "${tab.route}/root"
                                        if (tab.route == "search" && (atRoot || !popped)) searchRequest++
                                    } else {
                                        current = tab.route
                                        navigation.navigate(tab.route) {
                                            popUpTo(navigation.graph.findStartDestination().id) { saveState = true }
                                            launchSingleTop = true
                                            restoreState = true
                                        }
                                    }
                                },
                                icon = { VIcon(tab.icon, if (selected) Vleer.accent else Vleer.textSecondary) },
                                label = {
                                    Text(
                                        tab.title,
                                        color = if (selected) Vleer.accent else Vleer.textSecondary,
                                        style = Type.subtext,
                                    )
                                },
                                colors = NavigationBarItemDefaults.colors(indicatorColor = Vleer.elementHover),
                            )
                        }
                    }
                }
            }
            PlayerSheet(
                playerOpen,
                sheet,
                miniBar,
                miniCover,
                navigate = { parts ->
                    playerOpen = false
                    navigation.open(*parts)
                },
                close = { playerOpen = false },
            )
            MenuPopup(
                open = { parts ->
                    playerOpen = false
                    navigation.open(*parts)
                },
                back = { navigation.popBackStack() },
            )
            PromptDialog { parts -> navigation.open(*parts) }
            CoverPicker()
        }
    }
}
