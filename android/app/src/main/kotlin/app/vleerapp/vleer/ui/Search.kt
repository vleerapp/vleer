package app.vleerapp.vleer.ui

import androidx.compose.ui.Alignment
import androidx.compose.foundation.layout.Box
import androidx.compose.animation.fadeOut
import androidx.compose.animation.fadeIn
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.expandVertically
import androidx.compose.animation.core.tween
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.unit.max
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.SearchHit

private fun SearchHit.target() = when (kind) {
    "Song" -> Target.Song(stub(id, name, imageId = imageId))
    "Album" -> Target.Album(AlbumInfo(id, name, null, imageId, null))
    "Artist" -> Target.Artist(ArtistInfo(id, name, imageId))
    else -> Target.Playlist(PlaylistInfo(id, name, imageId, 0))
}

@Composable
fun Search(request: Int) {
    val navigation = LocalNavigation.current
    val manager = LocalFocusManager.current
    var text by rememberSaveable { mutableStateOf("") }
    var focused by remember { mutableStateOf(false) }
    var handled by rememberSaveable { mutableStateOf(request) }
    val focus = remember { FocusRequester() }
    val library by Engine.library.collectAsState()
    val hits by produceState(emptyList<SearchHit>(), text, library) {
        val term = text.trim()
        if (term.isEmpty()) {
            value = emptyList()
            return@produceState
        }
        delay(200)
        value = withContext(Dispatchers.IO) { runCatching { Engine.core.search(term, 50) }.getOrDefault(emptyList()) }
    }
    val searching = focused || text.isNotEmpty()

    LaunchedEffect(request) {
        if (request != handled) {
            handled = request
            focus.requestFocus()
        }
    }
    BackHandler(searching) {
        text = ""
        manager.clearFocus()
    }

    val state = rememberLazyListState()
    LaunchedEffect(state.isScrollInProgress) {
        if (state.isScrollInProgress) manager.clearFocus()
    }
    Screen("Search", root = true, actions = { if (!searching) AppMenu() }) { padding ->
        Column(Modifier.fillMaxSize().padding(top = padding.calculateTopPadding())) {
            AnimatedVisibility(
                !searching,
                enter = expandVertically(tween(300, easing = Ease)) + fadeIn(tween(300)),
                exit = shrinkVertically(tween(300, easing = Ease)) + fadeOut(tween(300)),
            ) {
                PageTitle("Search", Modifier.padding(horizontal = Vleer.margin).padding(bottom = Vleer.gap))
            }
            SearchField(
                text,
                "Songs, albums, artists",
                { text = it },
                Modifier.padding(horizontal = Vleer.margin).padding(bottom = Vleer.gapSmall),
                focus,
            ) { focused = it }
            Box(Modifier.fillMaxSize()) {
            if (hits.isEmpty()) {
                val keyboard = WindowInsets.ime.asPaddingValues().calculateBottomPadding()
                Box(
                    Modifier.fillMaxSize().padding(bottom = max(keyboard, padding.calculateBottomPadding())),
                    Alignment.Center,
                ) {
                    EmptyState(
                        R.drawable.ic_search,
                        if (text.isEmpty()) "Search your library" else "No results",
                        if (text.isEmpty()) null else "Nothing matches \"$text\".",
                    )
                }
            }
            LazyColumn(
                Modifier.fillMaxSize(),
                state,
                contentPadding = PaddingValues(bottom = padding.calculateBottomPadding()),
            ) {
                items(hits, key = { it.kind + it.id }) { hit ->
                    val song = hit.kind == "Song"
                    NavigationRow(
                        hit.name,
                        Modifier.padding(horizontal = Vleer.margin, vertical = 4.dp),
                        subtitle = hit.kind,
                        imageId = hit.imageId,
                        showsArt = true,
                        circular = hit.kind == "Artist",
                        arrow = !song,
                        onMenu = { Ui.menu = hit.target() },
                        onClick = {
                            when (hit.kind) {
                                "Song" -> Engine.player.playIds(listOf(hit.id))
                                "Album" -> navigation.open("album", hit.id)
                                "Artist" -> navigation.open("artist", hit.id, hit.name)
                                else -> navigation.open("playlist", hit.id)
                            }
                        },
                    ) {
                        if (song) IconTap(R.drawable.ic_dots, modifier = Modifier.width(32.dp)) { Ui.menu = hit.target() }
                    }
                }
            }
            }
        }
    }
}
