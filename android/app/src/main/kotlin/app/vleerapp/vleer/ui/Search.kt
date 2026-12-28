package app.vleerapp.vleer.ui

import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import uniffi.vleer_ffi.SourceBadges
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.foundation.layout.Box
import androidx.compose.animation.fadeOut
import androidx.compose.animation.fadeIn
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.expandVertically
import androidx.compose.animation.core.tween
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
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
import app.vleerapp.vleer.core.Catalogs
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.CatalogItem
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.SearchEntry
import uniffi.vleer_ffi.SearchPage

private val filters = listOf("All", "Songs", "Artists", "Albums", "Playlists")

@Composable
fun Search(request: Int) {
    val navigation = LocalNavigation.current
    val manager = LocalFocusManager.current
    var text by rememberSaveable { mutableStateOf("") }
    var focused by remember { mutableStateOf(false) }
    var handled by rememberSaveable { mutableStateOf(request) }
    val focus = remember { FocusRequester() }
    val library by Engine.library.collectAsState()
    val source = Store.watch { Store.catalogSource() }?.id
    val term = text.trim()
    val combined by produceState<Combined?>(null, term, source, library) {
        if (term.isEmpty()) {
            value = null
            return@produceState
        }
        suspend fun page(found: List<CatalogItem>) = withContext(Dispatchers.IO) {
            runCatching { Engine.core.searchPage(term, found) }.getOrNull()
        }
        if (source == null) {
            delay(200)
            value = Combined(page(emptyList()), null)
            return@produceState
        }
        val cached = Catalogs.searched(source, term)
        if (cached == null) {
            value = Combined(page(emptyList()), "Searching Apple Music...")
            delay(300)
        }
        val found = cached?.let { Result.success(it) } ?: Catalogs.search(source, term)
        value = Combined(
            page(found.getOrNull().orEmpty()),
            if (found.isFailure) "Could not search Apple Music" else null,
        )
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

    var filter by rememberSaveable { mutableIntStateOf(0) }
    LaunchedEffect(searching) {
        if (!searching) filter = 0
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
                onSearch = { manager.clearFocus() },
            ) { focused = it }
            AnimatedVisibility(
                searching,
                enter = expandVertically(tween(300, easing = Ease)) + fadeIn(tween(300)),
                exit = shrinkVertically(tween(300, easing = Ease)) + fadeOut(tween(300)),
            ) {
                Segments(
                    filters,
                    filter,
                    {
                        filter = it
                        state.requestScrollToItem(0)
                    },
                    Modifier.padding(horizontal = Vleer.margin).padding(bottom = Vleer.gapSmall),
                )
            }
            LazyColumn(
                Modifier.fillMaxSize(),
                state,
                contentPadding = PaddingValues(top = Vleer.gapSmall, bottom = padding.calculateBottomPadding()),
            ) {
                if (term.isEmpty()) {
                    item {
                        EmptyBlock { EmptyState(R.drawable.ic_search, "Search your library", null) }
                    }
                } else {
                    combined?.let { results(it, filter) }
                }
            }
        }
    }
}

private data class Combined(val page: SearchPage?, val note: String?)

private fun LazyListScope.results(combined: Combined, filter: Int) {
    var shown = false
    combined.page?.let { page ->
        when (filter) {
            0 -> {
                shown = page.top.isNotEmpty()
                itemsIndexed(page.top) { position, pick ->
                    val at = pick.index.toInt()
                    val line = position < page.top.lastIndex
                    val first = position == 0
                    when (pick.kind) {
                        ItemKind.SONG -> TrackRow(page.songs, at, line, first)
                        ItemKind.ARTIST -> ResultRow(page.artists[at], line, first)
                        ItemKind.ALBUM -> ResultRow(page.albums[at], line, first)
                        ItemKind.PLAYLIST -> ResultRow(page.playlists[at], line, first)
                    }
                }
            }

            1 -> {
                shown = page.songs.isNotEmpty()
                items(page.songs.size) { TrackRow(page.songs, it) }
            }

            else -> {
                val entries = listOf(page.artists, page.albums, page.playlists)[filter - 2]
                shown = entries.isNotEmpty()
                items(entries.chunked(2)) { pair ->
                    Row(
                        Modifier.padding(horizontal = Vleer.margin).padding(bottom = Vleer.gap),
                        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
                    ) {
                        pair.forEach { ResultCard(it, Modifier.weight(1f)) }
                        if (pair.size == 1) Spacer(Modifier.weight(1f))
                    }
                }
            }
        }
    }
    val note = combined.note ?: "No Results Found".takeIf { !shown }
    if (note != null) {
        item { Box(Modifier.padding(horizontal = Vleer.margin)) { Note(note) } }
    }
}

@Composable
private fun ResultRow(entry: SearchEntry, separator: Boolean, topSeparator: Boolean) {
    val navigation = LocalNavigation.current
    val imageId: String?
    val title: String
    val subtitle: String
    val badges: SourceBadges
    var target: Target? = null
    var circular = false
    val open: () -> Unit
    when (entry) {
        is SearchEntry.Artist -> {
            imageId = entry.artist.imageId
            title = entry.artist.name
            subtitle = "Artist"
            badges = Store.watch { Store.badges(ItemKind.ARTIST, entry.artist.id) }
            target = Target.Artist(entry.artist)
            circular = true
            open = { navigation.open("artist", entry.artist.id, entry.artist.name) }
        }

        is SearchEntry.Album -> {
            imageId = entry.album.imageId
            title = entry.album.title
            subtitle = labelled("Album", entry.album.artist)
            badges = Store.watch { Store.badges(ItemKind.ALBUM, entry.album.id) }
            target = Target.Album(entry.album)
            open = { navigation.open("album", entry.album.id) }
        }

        is SearchEntry.Playlist -> {
            imageId = entry.playlist.imageId
            title = entry.playlist.name
            subtitle = labelled("Playlist", count(entry.playlist.songCount.toInt(), "song"))
            badges = Store.watch { Store.badges(ItemKind.PLAYLIST, entry.playlist.id) }
            target = Target.Playlist(entry.playlist)
            open = { navigation.open("playlist", entry.playlist.id) }
        }

        is SearchEntry.Catalog -> {
            val item = entry.item
            imageId = item.artwork
            title = item.title
            circular = item.kind == ItemKind.ARTIST
            subtitle = when (item.kind) {
                ItemKind.ARTIST -> "Artist"
                ItemKind.ALBUM -> labelled("Album", item.credit)
                else -> labelled("Playlist", item.credit)
            }
            badges = Store.watch { Store.catalogBadges() }
            open = { navigation.openCatalog(item) }
        }
    }
    val menu: (() -> Unit)? = target?.let { { Ui.menu = it } }
    NavigationRow(
        title,
        Modifier.padding(horizontal = Vleer.margin)
            .separator(Vleer.rowArt + Vleer.gap, topSeparator, separator)
            .padding(vertical = 4.dp),
        subtitle = subtitle,
        imageId = imageId,
        showsArt = true,
        circular = circular,
        badges = badges,
        onMenu = menu,
        onClick = open,
    )
}

private fun labelled(kind: String, detail: String?) =
    if (detail.isNullOrEmpty()) kind else "$kind · $detail"

@Composable
private fun ResultCard(entry: SearchEntry, modifier: Modifier) {
    val navigation = LocalNavigation.current
    when (entry) {
        is SearchEntry.Catalog -> CatalogCard(entry.item, modifier)
        is SearchEntry.Artist -> MediaCard(
            entry.artist.imageId,
            entry.artist.name,
            null,
            modifier,
            onMenu = { Ui.menu = Target.Artist(entry.artist) },
            circular = true,
            badges = Store.watch { Store.badges(ItemKind.ARTIST, entry.artist.id) },
        ) { navigation.open("artist", entry.artist.id, entry.artist.name) }
        is SearchEntry.Album -> MediaCard(
            entry.album.imageId,
            entry.album.title,
            entry.album.artist,
            modifier,
            onMenu = { Ui.menu = Target.Album(entry.album) },
            badges = Store.watch { Store.badges(ItemKind.ALBUM, entry.album.id) },
        ) { navigation.open("album", entry.album.id) }
        is SearchEntry.Playlist -> MediaCard(
            entry.playlist.imageId,
            entry.playlist.name,
            count(entry.playlist.songCount.toInt(), "song"),
            modifier,
            onMenu = { Ui.menu = Target.Playlist(entry.playlist) },
            badges = Store.watch { Store.badges(ItemKind.PLAYLIST, entry.playlist.id) },
        ) { navigation.open("playlist", entry.playlist.id) }
    }
}
