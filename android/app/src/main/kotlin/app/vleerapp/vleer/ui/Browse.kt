package app.vleerapp.vleer.ui

import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.geometry.Offset
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.foundation.background
import androidx.compose.animation.core.animate
import android.util.Log
import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.snapping.SnapPosition
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyGridScope
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.min
import androidx.compose.ui.unit.sp
import androidx.navigation.NavController
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Catalogs
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.LIMIT
import app.vleerapp.vleer.core.Store
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.AlbumTrack
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.ArtistRelease
import uniffi.vleer_ffi.ArtistReleases
import uniffi.vleer_ffi.CatalogAlbumPage
import uniffi.vleer_ffi.CatalogArtistPage
import uniffi.vleer_ffi.CatalogItem
import uniffi.vleer_ffi.CatalogRow
import uniffi.vleer_ffi.catalogCredits
import uniffi.vleer_ffi.DownloadState
import uniffi.vleer_ffi.GenreInfo
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.RecentInfo
import uniffi.vleer_ffi.SongInfo
import uniffi.vleer_ffi.SongOrder
import uniffi.vleer_ffi.SourceBadges
import java.text.Normalizer
import java.util.concurrent.ConcurrentHashMap


private val welcome = """
                __
 _      _____  / /________  ____ ___  ___
| | /| / / _ \/ / ___/ __ \/ __ `__ \/ _ \
| |/ |/ /  __/ / /__/ /_/ / / / / / /  __/
|__/|__/\___/_/\___/\____/_/ /_/ /_/\___/
""".trimIndent()

enum class SortKey(val title: String) {
    PLAYLIST("Playlist Order"),
    ADDED("Date Added"),
    NAME("Name"),
    ARTIST("Artist"),
    ALBUM("Album"),
    RELEASE("Release Date");

    val startsAscending get() = this != ADDED && this != RELEASE

    val alphabetical get() = this == NAME || this == ARTIST || this == ALBUM

    fun detail(ascending: Boolean) = when (this) {
        PLAYLIST -> if (ascending) "As added" else "Reversed"
        ADDED, RELEASE -> if (ascending) "Oldest first" else "Newest first"
        else -> if (ascending) "A-Z" else "Z-A"
    }
}

data class SortOrder(val key: SortKey, val ascending: Boolean)

class SortState(private val store: String, val keys: List<SortKey>) {
    var order by mutableStateOf(load())
        private set

    private fun load(): SortOrder {
        val key = Engine.preferences.getString("sort.$store.key", null)?.let { name -> keys.find { it.name == name } }
            ?: return SortOrder(keys.first(), keys.first().startsAscending)
        return SortOrder(key, Engine.preferences.getBoolean("sort.$store.ascending", key.startsAscending))
    }

    fun select(key: SortKey) {
        order = SortOrder(key, if (order.key == key) !order.ascending else key.startsAscending)
        Engine.preferences.edit()
            .putString("sort.$store.key", order.key.name)
            .putBoolean("sort.$store.ascending", order.ascending)
            .apply()
    }
}

@Composable
fun rememberSort(store: String, vararg keys: SortKey) = remember(store) { SortState(store, keys.toList()) }

data class Fields(
    val id: String,
    val name: String,
    val artist: String = "",
    val album: String = "",
    val date: String = "",
)

private fun songFields(song: SongInfo) = Fields(song.id, song.title, song.artist, song.album.orEmpty())

private val marks = Regex("\\p{Mn}+")

private fun letter(text: String): String {
    val first = Normalizer.normalize(text.take(2), Normalizer.Form.NFD).replace(marks, "").uppercase().firstOrNull()
    return if (first != null && first in 'A'..'Z') first.toString() else "#"
}

private fun letterText(key: SortKey, fields: Fields) = when (key) {
    SortKey.ARTIST -> fields.artist
    SortKey.ALBUM -> fields.album
    else -> fields.name
}

private fun <T> arrange(
    items: List<T>,
    order: SortOrder,
    ranks: Map<String, Int>,
    dates: Map<String, String>,
    fields: (T) -> Fields,
): List<T> {
    val entries = items.mapIndexed { position, item -> Triple(item, fields(item), position) }
    val text = String.CASE_INSENSITIVE_ORDER
    fun date(entry: Fields) = entry.date.ifEmpty { dates[entry.id].orEmpty() }
    val comparator = Comparator<Triple<T, Fields, Int>> { a, b ->
        val left = a.second
        val right = b.second
        if (order.key.alphabetical) {
            val leftSymbol = letter(letterText(order.key, left)) == "#"
            val rightSymbol = letter(letterText(order.key, right)) == "#"
            if (leftSymbol != rightSymbol) return@Comparator if (leftSymbol) 1 else -1
        }
        val result = when (order.key) {
            SortKey.PLAYLIST -> a.third.compareTo(b.third)
            SortKey.ADDED -> (ranks[right.id] ?: Int.MAX_VALUE).compareTo(ranks[left.id] ?: Int.MAX_VALUE)
            SortKey.NAME -> text.compare(left.name, right.name)
            SortKey.ARTIST -> text.compare(left.artist, right.artist).takeIf { it != 0 }
                ?: text.compare(left.name, right.name)
            SortKey.ALBUM -> text.compare(left.album, right.album).takeIf { it != 0 }
                ?: text.compare(left.name, right.name)
            SortKey.RELEASE -> date(left).compareTo(date(right))
        }
        if (order.ascending) result else -result
    }
    return entries.sortedWith(comparator).map { it.first }
}

@Composable
private fun <T> arranged(items: List<T>, order: SortOrder, fields: (T) -> Fields): List<T> {
    val ranks = Store.watch { Store.ranks() }
    val dates = Store.watch { Store.dates() }
    return remember(items, order, ranks, dates) { arrange(items, order, ranks, dates, fields) }
}

@Composable
fun SortButton(state: SortState) {
    var open by remember { mutableStateOf(false) }
    Box {
        CircleButton(R.drawable.ic_sort, width = 44.dp, modifier = Modifier.size(44.dp)) { open = true }
        DropdownMenu(open, { open = false }, Modifier.flush(), containerColor = Vleer.element) {
            state.keys.forEach { key ->
                val active = state.order.key == key
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(key.title, style = Type.body)
                            if (active) {
                                Text(key.detail(state.order.ascending), color = Vleer.textSecondary, style = Type.subtext)
                            }
                        }
                    },
                    leadingIcon = { if (active) VIcon(R.drawable.ic_check) else Spacer(Modifier.size(24.dp)) },
                    onClick = {
                        state.select(key)
                        open = false
                    },
                )
            }
        }
    }
}

@Composable
private fun MoreButton(target: Target) {
    CircleButton(R.drawable.ic_dots, Modifier.size(44.dp), Vleer.textSecondary, 44.dp) { Ui.menu = target }
}

@Composable
private fun LibraryBar(enabled: Boolean, onPlay: () -> Unit, onShuffle: () -> Unit, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(Vleer.gap)) {
        VButton("Play", R.drawable.ic_play, Modifier.weight(1f), Variant.ACCENT, enabled, onPlay)
        VButton("Shuffle", R.drawable.ic_shuffle, Modifier.weight(1f), enabled = enabled, onClick = onShuffle)
    }
}

@Composable
private fun DownloadButton(ids: List<String>) {
    val activity by Engine.activity.collectAsState()
    val key = "downloadState:${ids.hashCode()}"
    val state = Store.read(key, DownloadState.Unavailable as DownloadState) { downloadState(ids) }
    LaunchedEffect(key, activity.pending) { Store.reload(key) }
    when (val current = state) {
        DownloadState.Unavailable -> Spacer(Modifier.size(48.dp))
        DownloadState.Available -> CircleButton(R.drawable.ic_download) {
            Engine.perform { downloadSongs(ids) }
            Engine.trackDownloads()
        }

        is DownloadState.Pending -> {
            val total = (current.downloaded + current.pending).toInt()
            val partial = if (activity.current in ids) activity.ratio else 0f
            Box(
                Modifier.size(48.dp).clickable {
                    val pending = ids.filter { it in activity.pending }
                    Engine.perform { removeSongDownloads(pending) }
                },
                contentAlignment = Alignment.Center,
            ) {
                ProgressRing(if (total > 0) (current.downloaded.toInt() + partial) / total else 0f, 28.dp)
                Box(Modifier.size(8.dp).background(Vleer.text))
            }
        }

        DownloadState.Downloaded -> CircleButton(R.drawable.ic_download_off, tint = Vleer.destructive) {
            Engine.perform { removeSongDownloads(ids) }
        }
    }
}

private class Group<T>(val letter: String?, val items: List<IndexedValue<T>>)

private fun <T> groups(items: List<T>, order: SortOrder, fields: (T) -> Fields): List<Group<T>> {
    if (!order.key.alphabetical) return listOf(Group(null, items.withIndex().toList()))
    val result = mutableListOf<Group<T>>()
    var current = mutableListOf<IndexedValue<T>>()
    var last: String? = null
    items.forEachIndexed { index, item ->
        val next = letter(letterText(order.key, fields(item)))
        if (next != last) {
            if (current.isNotEmpty()) result += Group(last, current)
            last = next
            current = mutableListOf()
        }
        current += IndexedValue(index, item)
    }
    if (current.isNotEmpty()) result += Group(last, current)
    return result
}

@Composable
private fun LetterSidebar(letters: Set<String>, descending: Boolean, modifier: Modifier, select: (String) -> Unit) {
    val alphabet = remember(descending) {
        val base = ('A'..'Z').map { it.toString() }
        (if (descending) base.reversed() else base) + "#"
    }
    val haptic = LocalHapticFeedback.current
    val present by rememberUpdatedState(letters)
    val pick by rememberUpdatedState(select)
    Column(
        modifier.width(Vleer.margin).pointerInput(alphabet) {
            awaitEachGesture {
                var last: String? = null
                val down = awaitFirstDown()
                var change = down
                while (change.pressed) {
                    change.consume()
                    val index = (change.position.y / 16.dp.toPx()).toInt().coerceIn(0, alphabet.lastIndex)
                    val target = alphabet.drop(index).firstOrNull { it in present }
                        ?: alphabet.lastOrNull { it in present }
                    if (target != null && target != last) {
                        last = target
                        haptic.performHapticFeedback(HapticFeedbackType.SegmentTick)
                        pick(target)
                    }
                    change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                }
            }
        },
    ) {
        alphabet.forEach {
            Text(
                it,
                Modifier.fillMaxWidth().height(16.dp),
                color = Vleer.accent.copy(alpha = if (it in letters) 1f else 0.35f),
                style = Type.subtext.copy(lineHeight = 16.sp),
                textAlign = TextAlign.Center,
            )
        }
    }
}

@Composable
private fun <T : Any> SortedScreen(
    title: String,
    prompt: String,
    items: List<T>,
    sort: SortState,
    fields: (T) -> Fields,
    grid: Boolean,
    actions: @Composable () -> Unit = {},
    bar: (@Composable (List<T>, Modifier) -> Unit)? = null,
    empty: (@Composable () -> Unit)? = null,
    root: Boolean = false,
    content: @Composable (index: Int, item: T, all: List<T>) -> Unit,
) {
    var search by rememberSaveable { mutableStateOf("") }
    var focused by remember { mutableStateOf(false) }
    var reveal by remember { mutableFloatStateOf(if (search.isEmpty()) 0f else 1f) }
    val slot = with(LocalDensity.current) { 64.dp.toPx() }
    val pinned by rememberUpdatedState(focused || search.isNotEmpty())
    val pull = remember(slot) {
        object : NestedScrollConnection {
            private fun move(amount: Float): Offset {
                val next = (reveal + amount / slot).coerceIn(0f, 1f)
                val used = (next - reveal) * slot
                reveal = next
                return Offset(0f, used)
            }

            override fun onPreScroll(available: Offset, source: NestedScrollSource) =
                if (available.y < 0f && !pinned) move(available.y) else Offset.Zero

            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource) =
                if (available.y > 0f && source == NestedScrollSource.UserInput) move(available.y) else Offset.Zero

            override suspend fun onPreFling(available: Velocity): Velocity {
                if (reveal > 0f && reveal < 1f) {
                    animate(reveal, if (reveal > 0.5f) 1f else 0f) { value, _ -> reveal = value }
                }
                return Velocity.Zero
            }
        }
    }
    val shown = arranged(items, sort.order, fields)
    val visible = remember(shown, search) {
        val term = search.trim()
        if (term.isEmpty()) {
            shown
        } else {
            shown.filter {
                val entry = fields(it)
                entry.name.contains(term, true) || entry.artist.contains(term, true)
            }
        }
    }
    val grouped = remember(visible, sort.order) { groups(visible, sort.order, fields) }
    val state = rememberLazyGridState()
    val scrolled by rememberScrolled(state)
    val scope = rememberCoroutineScope()
    val inset = if (grid) 0.dp else Vleer.margin
    val bare = items.isEmpty() && empty != null
    val leading = 1 + (if (bar != null && !bare) 1 else 0) + (if (bare) 1 else 0)
    val letters = remember(grouped, leading) {
        var index = leading
        buildMap {
            grouped.forEach { group ->
                group.letter?.let { put(it, index++) }
                index += group.items.size
            }
        }
    }

    fun LazyGridScope.full(body: @Composable () -> Unit) = item(span = { GridItemSpan(maxLineSpan) }) { body() }

    Screen(
        title,
        scrolled,
        root,
        actions = {
            actions()
            SortButton(sort)
            if (root) AppMenu()
        },
        overlay = { padding ->
            if (letters.isNotEmpty() && search.isEmpty()) {
                LetterSidebar(letters.keys, !sort.order.ascending, Modifier.align(Alignment.CenterEnd)) { target ->
                    letters[target]?.let { scope.launch { state.scrollToItem(it) } }
                }
            }
        },
    ) { padding ->
        val direction = LocalLayoutDirection.current
        LazyVerticalGrid(
            if (grid) GridCells.Adaptive(150.dp) else GridCells.Fixed(1),
            Modifier.fillMaxSize().nestedScroll(pull),
            state,
            contentPadding = PaddingValues(
                start = if (grid) Vleer.margin else 0.dp,
                end = if (grid) Vleer.margin else padding.calculateEndPadding(direction),
                top = padding.calculateTopPadding(),
                bottom = padding.calculateBottomPadding(),
            ),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
            verticalArrangement = Arrangement.spacedBy(if (grid) Vleer.gap else 0.dp),
        ) {
            full {
                Column {
                    val shownSearch = if (pinned) 1f else reveal
                    PageTitle(
                        title,
                        Modifier.padding(horizontal = inset)
                            .padding(bottom = if (grid) Vleer.gapSmall * shownSearch.coerceAtLeast(0f) else Vleer.gapSmall),
                    )
                    if (reveal > 0f || pinned) {
                        val fraction = shownSearch
                        SearchField(
                            search,
                            prompt,
                            { search = it },
                            Modifier.padding(horizontal = inset).padding(
                                top = Vleer.gapSmall * fraction,
                                bottom = if (grid) 0.dp else Vleer.gapSmall * fraction,
                            ),
                            reveal = fraction,
                        ) { focused = it }
                    }
                }
            }
            if (bare) full { EmptyBlock { empty?.invoke() } }
            if (bar != null && !bare) {
                val below = when {
                    grid -> 0.dp
                    grouped.firstOrNull()?.letter != null -> Vleer.gap
                    else -> Vleer.gap - Vleer.rowPadding
                }
                full {
                    val above = if (grid) 0.dp else Vleer.gapSmall
                    bar(visible, Modifier.padding(horizontal = inset).padding(top = above, bottom = below))
                }
            }
            grouped.forEachIndexed { section, group ->
                group.letter?.let { name ->
                    full {
                        Text(
                            name,
                            Modifier.fillMaxWidth().padding(horizontal = inset)
                                .padding(
                                    top = when {
                                        section > 0 -> 24.dp
                                        !grid && bar == null -> Vleer.gapSmall
                                        else -> 0.dp
                                    },
                                )
                                .padding(bottom = Vleer.gapSmall).separator().padding(bottom = Vleer.gapSmall),
                            color = Vleer.text,
                            style = Type.sectionTitle,
                        )
                    }
                }
                items(group.items) { entry -> content(entry.index, entry.value, visible) }
            }
        }
    }
}

@Composable
private fun Songs() {
    val playback by Engine.player.playback.collectAsState()
    val songs = Store.watch { Store.songs() }
    val sort = rememberSort("songs", SortKey.ADDED, SortKey.NAME, SortKey.ARTIST, SortKey.ALBUM, SortKey.RELEASE)
    SortedScreen(
        "Songs",
        "Search songs",
        songs,
        sort,
        ::songFields,
        grid = false,
        bar = { visible, modifier ->
            LibraryBar(
                visible.isNotEmpty(),
                { Engine.player.play(visible, 0) },
                { Engine.player.shuffle(visible) },
                modifier,
            )
        },
        empty = { EmptyState(R.drawable.ic_songs, "No songs yet", "Add a server in Settings.") },
    ) { index, song, all ->
        SongRow(
            song,
            playback.song?.id == song.id,
            { Engine.player.play(all, index) },
            { Ui.menu = Target.Song(song) },
            separator = index < all.lastIndex,
        )
    }
}

private fun playLibrary(shuffled: Boolean) = Engine.perform {
    val songs = songs(null, SongOrder.ALBUM, true, 0, LIMIT)
    if (songs.isEmpty()) return@perform
    if (shuffled) Engine.player.shuffle(songs) else Engine.player.play(songs, 0)
}

@Composable
private fun Albums() {
    val navigation = LocalNavigation.current
    val albums = Store.watch { Store.albums() }
    val sort = rememberSort("albums", SortKey.ADDED, SortKey.NAME, SortKey.ARTIST, SortKey.RELEASE)
    SortedScreen(
        "Albums",
        "Search albums",
        albums,
        sort,
        { album: AlbumInfo -> Fields(album.id, album.title, album.artist.orEmpty(), date = album.year.orEmpty()) },
        grid = true,
        bar = { _, modifier -> LibraryBar(true, { playLibrary(false) }, { playLibrary(true) }, modifier) },
    ) { _, album, _ ->
        MediaCard(
            album.imageId,
            album.title,
            album.artist,
            onMenu = { Ui.menu = Target.Album(album) },
            badges = Store.watch { Store.badges(ItemKind.ALBUM, album.id) },
        ) { navigation.open("album", album.id) }
    }
}

@Composable
private fun Artists() {
    val navigation = LocalNavigation.current
    val artists = Store.watch { Store.artists() }
    val sort = rememberSort("artists", SortKey.ADDED, SortKey.NAME)
    SortedScreen(
        "Artists",
        "Search artists",
        artists,
        sort,
        { artist: ArtistInfo -> Fields(artist.id, artist.name, artist.name) },
        grid = false,
    ) { _, artist, _ ->
        NavigationRow(
            artist.name,
            Modifier.padding(horizontal = Vleer.margin, vertical = 4.dp),
            imageId = artist.imageId,
            showsArt = true,
            circular = true,
            badges = Store.watch { Store.badges(ItemKind.ARTIST, artist.id) },
            onMenu = { Ui.menu = Target.Artist(artist) },
            onClick = { navigation.open("artist", artist.id, artist.name) },
        )
    }
}

@Composable
fun Playlists() {
    val navigation = LocalNavigation.current
    val playlists = Store.watch { Store.playlists() }
    val sort = rememberSort("playlists", SortKey.ADDED, SortKey.NAME)
    SortedScreen(
        "Playlists",
        "Search playlists",
        playlists,
        sort,
        { playlist: PlaylistInfo -> Fields(playlist.id, playlist.name) },
        grid = true,
        root = true,
        empty = { EmptyState(R.drawable.ic_playlist, "No playlists yet", "Create one with the plus button.") },
        actions = {
            CircleButton(R.drawable.ic_plus, width = 44.dp, modifier = Modifier.size(44.dp)) {
                Ui.prompt = Prompt.Create(null)
            }
        },
    ) { _, playlist, _ ->
        MediaCard(
            playlist.imageId,
            playlist.name,
            count(playlist.songCount.toInt(), "song"),
            onMenu = { Ui.menu = Target.Playlist(playlist) },
            badges = Store.watch { Store.badges(ItemKind.PLAYLIST, playlist.id) },
        ) { navigation.open("playlist", playlist.id) }
    }
}

@Composable
private fun Genres() {
    val navigation = LocalNavigation.current
    val genres = Store.watch { Store.genres() }
    val sort = rememberSort("genres", SortKey.ADDED, SortKey.NAME)
    SortedScreen(
        "Genres",
        "Search genres",
        genres,
        sort,
        { genre: GenreInfo -> Fields(genre.id, genre.name) },
        grid = true,
    ) { _, genre, _ ->
        MediaCard(
            genre.imageId,
            genre.name,
            count(genre.songCount.toInt(), "song"),
            onMenu = { Ui.menu = Target.Genre(genre) },
        ) { navigation.open("genre", genre.id, genre.name) }
    }
}

@Composable
fun Section(name: String) {
    when (name) {
        "Songs" -> Songs()
        "Albums" -> Albums()
        "Artists" -> Artists()
        else -> Genres()
    }
}

@Composable
fun Welcome(modifier: Modifier = Modifier.padding(horizontal = Vleer.margin)) {
    BoxWithConstraints(Modifier.fillMaxWidth().then(modifier)) {
        val size = with(LocalDensity.current) { min(maxWidth / 27.5f, 13.dp).toSp() }
        Text(
            welcome,
            color = Vleer.accent,
            style = Type.subtext.copy(fontSize = size, lineHeight = size * 1.25f),
            softWrap = false,
        )
    }
}

private fun RecentInfo.target(): Target =
    if (isAlbum) {
        Target.Album(AlbumInfo(id, title, artist, imageId, year))
    } else {
        Target.Song(stub(id, title, artist.orEmpty(), imageId))
    }

fun NavController.openCatalog(item: CatalogItem) = Engine.openCatalog(item) { open(*it) }

private val kept = ConcurrentHashMap<String, Any>()

private val releaseTracks = mutableStateMapOf<String, List<AlbumTrack>>()

@Suppress("UNCHECKED_CAST")
@Composable
private fun <T : Any> held(key: String, vararg inputs: Any?, load: suspend () -> T?): T? {
    val value by produceState(kept[key] as T?, key, *inputs) {
        val next = load()
        if (next == null) kept.remove(key) else kept[key] = next
        value = next
    }
    return value
}

fun CatalogRow.track(): AlbumTrack = song?.let { AlbumTrack.Owned(it, true) } ?: AlbumTrack.Missing(item)


private fun playTracks(tracks: List<AlbumTrack>, index: Int = 0, shuffled: Boolean = false) = Engine.perform {
    val missing = tracks.filterIsInstance<AlbumTrack.Missing>().map { it.item }
    val streamed = if (missing.isEmpty()) emptyList() else catalogSongs(missing)
    val next = streamed.iterator()
    val songs = tracks.map { if (it is AlbumTrack.Owned) it.song else next.next() }
    val playable = songs.filterNotNull()
    when {
        playable.isEmpty() || (!shuffled && songs.getOrNull(index) == null) -> Engine.unavailable()
        shuffled -> Engine.player.shuffle(playable)
        else -> Engine.player.play(playable, songs.take(index).count { it != null })
    }
}

private suspend fun matchRows(items: List<CatalogItem>): List<AlbumTrack> = withContext(Dispatchers.IO) {
    runCatching { Engine.core.catalogRows(items) }
        .onFailure { Log.w("vleer", "could not compare with the library", it) }
        .getOrElse { items.map { CatalogRow(it, null) } }
        .map { it.track() }
}

private suspend fun fill(albumId: String, page: CatalogAlbumPage): List<AlbumTrack>? = withContext(Dispatchers.IO) {
    runCatching { Engine.core.catalogFillAlbum(albumId, page.tracks) }
        .onFailure { Log.w("vleer", "could not fill the album", it) }
        .getOrNull()
}

@Composable
fun matched(items: List<CatalogItem>): List<AlbumTrack> {
    val library by Engine.library.collectAsState()
    return held("rows:${items.map { it.id }.hashCode()}", items, library) { matchRows(items) }.orEmpty()
}

@Composable
fun TrackRow(
    tracks: List<AlbumTrack>,
    index: Int,
    separator: Boolean = index < tracks.lastIndex,
    topSeparator: Boolean = index == 0,
) {
    val playback by Engine.player.playback.collectAsState()
    when (val track = tracks[index]) {
        is AlbumTrack.Owned -> SongRow(
            track.song,
            playback.song?.id == track.song.id,
            { playTracks(tracks, index) },
            { Ui.menu = Target.Song(track.song) },
            separator = separator,
            topSeparator = topSeparator,
            apple = track.onApple,
        )

        is AlbumTrack.Missing -> SongRow(
            stub(track.item.id, track.item.title, track.item.credit, track.item.artwork),
            playback.song?.id == "catalog:${track.item.id}",
            { playTracks(tracks, index) },
            { Ui.menu = Target.Missing(track.item) },
            separator = separator,
            topSeparator = topSeparator,
            remote = true,
        )
    }
}

private fun LazyListScope.trackRows(tracks: List<AlbumTrack>) {
    itemsIndexed(tracks) { index, _ -> TrackRow(tracks, index) }
}

@Composable
fun CatalogCard(item: CatalogItem, modifier: Modifier = Modifier, badged: Boolean = true) {
    val navigation = LocalNavigation.current
    val scope = rememberCoroutineScope()
    val menu: (() -> Unit)? = if (item.kind == ItemKind.SONG) {
        {
            scope.launch(Dispatchers.IO) {
                val owned = runCatching { Engine.core.catalogRows(listOf(item)).firstOrNull()?.song }.getOrNull()
                Ui.menu = owned?.let { Target.Song(it) } ?: Target.Missing(item)
            }
        }
    } else {
        null
    }
    val subtitle = if (item.kind == ItemKind.ALBUM) {
        listOfNotNull(item.year, item.credit.takeIf { it.isNotEmpty() }).joinToString(" · ")
    } else {
        item.credit
    }
    MediaCard(
        item.artwork,
        item.title,
        subtitle,
        modifier,
        onMenu = menu,
        circular = item.kind == ItemKind.ARTIST,
        badges = if (badged) Store.watch { Store.catalogBadges() } else null,
    ) {
        navigation.openCatalog(item)
    }
}

@Composable
fun <T> Shelf(
    title: String,
    items: List<T>,
    badges: SourceBadges? = null,
    card: @Composable (T) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(Vleer.gap)) {
        BoxWithConstraints(Modifier.fillMaxWidth().padding(horizontal = Vleer.margin)) {
            if (badges != null && maxWidth < 300.dp) {
                Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
                    SectionTitle(title)
                    SourceBadgeRow(badges, large = true)
                }
            } else {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(Vleer.gapSmall),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        title,
                        Modifier.weight(1f),
                        color = Vleer.text,
                        style = Type.sectionTitle,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    if (badges != null) SourceBadgeRow(badges, large = true)
                }
            }
        }
        val row = rememberLazyListState()
        LazyRow(
            state = row,
            contentPadding = PaddingValues(horizontal = Vleer.margin),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
            flingBehavior = rememberSnapFlingBehavior(row, SnapPosition.Start),
        ) {
            items(items) { card(it) }
        }
    }
}

@Composable
fun Home() {
    val navigation = LocalNavigation.current
    val played = Store.watch { Store.played() }
    val added = Store.watch { Store.added() }
    val shelves = Catalogs.shelves()
    val applePlayed = shelves.filter { it.title.isRecentlyPlayed() }.flatMap { it.items }
    val recentKeys = played.mapTo(mutableSetOf()) { recentKey(it.title, it.artist.orEmpty()) }
    val mergedPlayed = buildList {
        played.forEach { add(HomePlayedEntry(recent = it)) }
        applePlayed.forEach { item ->
            if (recentKeys.add(recentKey(item.title, item.credit))) {
                add(HomePlayedEntry(catalog = item))
            }
        }
    }
    val otherShelves = shelves.filterNot { it.title.isRecentlyPlayed() }
    val state = rememberLazyListState()

    Screen(
        "Home",
        root = true,
        actions = { AppMenu() },
    ) { padding ->
        LazyColumn(
            Modifier.fillMaxSize(),
            state,
            contentPadding = padding,
            verticalArrangement = Arrangement.spacedBy(Vleer.section),
        ) {
            item {
                Column(verticalArrangement = Arrangement.spacedBy(Vleer.gapSmall)) {
                    PageTitle("Home", Modifier.padding(horizontal = Vleer.margin))
                    Welcome()
                }
            }
            if (mergedPlayed.isEmpty() && added.isEmpty() && otherShelves.isEmpty()) {
                item {
                    EmptyBlock {
                        EmptyState(R.drawable.ic_home, "Nothing here yet", "Add a music folder or a server in Settings.")
                    }
                }
            }
            if (mergedPlayed.isNotEmpty()) {
                item {
                    val apple = Store.watch { Store.catalogBadges() }
                    val badges = mergedPlayed.map { entry ->
                        entry.recent?.let { recentBadges(it.isAlbum, it.id) } ?: apple
                    }
                    val title = sharedApple(badges)
                    Shelf("Recently Played", mergedPlayed.zip(badges), title) { (entry, own) ->
                        entry.recent?.let { recent ->
                            MediaCard(
                                recent.imageId,
                                recent.title,
                                recent.artist.orEmpty(),
                                Modifier.width(156.dp),
                                onMenu = { Ui.menu = recent.target() },
                                badges = own.takeIf { title == null },
                            ) {
                                if (recent.isAlbum) navigation.open("album", recent.id)
                                else Engine.player.playIds(listOf(recent.id))
                            }
                        }
                        entry.catalog?.let {
                            CatalogCard(it, Modifier.width(156.dp), badged = title == null)
                        }
                    }
                }
            }
            if (added.isNotEmpty()) {
                item {
                    val badges = added.map { recentBadges(it.isAlbum, it.id) }
                    val title = sharedApple(badges)
                    Shelf("Recently Added", added.zip(badges), title) { (entry, own) ->
                        MediaCard(
                            entry.imageId,
                            entry.title,
                            entry.artist.orEmpty(),
                            Modifier.width(156.dp),
                            onMenu = { Ui.menu = entry.target() },
                            badges = own.takeIf { title == null },
                        ) {
                            if (entry.isAlbum) navigation.open("album", entry.id)
                            else Engine.player.playIds(listOf(entry.id))
                        }
                    }
                }
            }
            otherShelves.forEach { shelf ->
                item {
                    Shelf(shelf.title, shelf.items, Store.watch { Store.catalogBadges() }) {
                        CatalogCard(it, Modifier.width(156.dp), badged = false)
                    }
                }
            }
        }
    }
}

@Composable
private fun recentBadges(album: Boolean, id: String) =
    Store.watch { Store.badges(if (album) ItemKind.ALBUM else ItemKind.SONG, id) }

private data class HomePlayedEntry(val recent: RecentInfo? = null, val catalog: CatalogItem? = null)

private fun String.isRecentlyPlayed() = trim().lowercase() in setOf(
    "recently played", "played recently", "zuletzt gehört", "kürzlich gespielt",
    "récemment écoutés", "récemment écouté", "reproduits récemment",
    "ascoltati di recente", "reproduzidos recentemente",
)

private fun recentKey(title: String, artist: String) =
    "${title.trim().lowercase()}\u0000${artist.trim().lowercase()}"

private class Destination(val title: String, @DrawableRes val icon: Int)

private val sections = listOf(
    Destination("Songs", R.drawable.ic_songs),
    Destination("Albums", R.drawable.ic_album),
    Destination("Artists", R.drawable.ic_artist),
    Destination("Genres", R.drawable.ic_genres),
)

@Composable
fun Library() {
    val navigation = LocalNavigation.current
    val recent = Store.watch { Store.recent() }
    val state = rememberLazyGridState()
    val added = Store.watch { Store.added() }

    val recentAll = recent.map {
        Store.watch { Store.badges(ItemKind.ALBUM, it.id) }
    }
    val shared = sharedApple(recentAll)
    Screen(
        "Library",
        root = true,
        actions = { AppMenu() },
    ) { padding ->
        LazyVerticalGrid(
            GridCells.Adaptive(150.dp),
            Modifier.fillMaxSize(),
            state,
            contentPadding = PaddingValues(
                start = Vleer.margin,
                end = Vleer.margin,
                top = padding.calculateTopPadding(),
                bottom = padding.calculateBottomPadding(),
            ),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
            verticalArrangement = Arrangement.spacedBy(Vleer.gap),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Column {
                    PageTitle("Library", Modifier.padding(bottom = Vleer.gapSmall))
                    StatusList(Modifier.padding(bottom = Vleer.gapSmall))
                    sections.forEach { section ->
                        NavigationRow(
                            section.title,
                            Modifier.separator(24.dp + Vleer.gap),
                            icon = section.icon,
                            onClick = { navigation.open("section", section.title) },
                        )
                    }
                }
            }
            if (recent.isEmpty() && added.isEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }) {
                    EmptyBlock {
                        EmptyState(R.drawable.ic_library, "Nothing here yet", "Add a music folder or a server in Settings.")
                    }
                }
            }
            if (recent.isNotEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }) { SectionTitle("Recently Added", badges = shared) }
            }
            items(recent, key = { it.kind + it.id }) { entry ->
                val own = Store.watch { Store.badges(ItemKind.ALBUM, entry.id) }
                MediaCard(
                    entry.imageId,
                    entry.title,
                    entry.subtitle,
                    badges = own.takeIf { shared == null },
                    onMenu = { Ui.menu = Target.Album(AlbumInfo(entry.id, entry.title, entry.subtitle, entry.imageId, null)) },
                ) { navigation.open("album", entry.id) }
            }
        }
    }
}

@Composable
private fun DetailHeader(
    imageId: String?,
    title: String,
    subtitle: String,
    artists: List<String> = emptyList(),
    circular: Boolean = false,
    badges: SourceBadges? = null,
) {
    val navigation = LocalNavigation.current
    var choosing by remember { mutableStateOf(false) }
    fun open(name: String) = Engine.openArtist(name) { navigation.open(*it) }
    Column(
        Modifier.fillMaxWidth().padding(horizontal = Vleer.margin),
        verticalArrangement = Arrangement.spacedBy(Vleer.gap),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Cover(imageId, Modifier.size(240.dp), circular, large = true)
        Column(verticalArrangement = Arrangement.spacedBy(4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            val heading = Type.sectionTitle.copy(lineBreak = LineBreak.Heading)
            Text(title, color = Vleer.text, style = heading, textAlign = TextAlign.Center)
            if (artists.isNotEmpty()) {
                Box {
                    Text(
                        artists.first(),
                        Modifier.clickable {
                            if (artists.size == 1) open(artists.first()) else choosing = true
                        },
                        color = Vleer.text,
                        style = heading.copy(fontWeight = FontWeight.Normal),
                        textAlign = TextAlign.Center,
                    )
                    DropdownMenu(choosing, { choosing = false }, Modifier.flush(), containerColor = Vleer.element) {
                        artists.forEach { name ->
                            DropdownMenuItem(
                                text = { Text(name, style = Type.body) },
                                leadingIcon = { VIcon(R.drawable.ic_artist) },
                                onClick = {
                                    choosing = false
                                    open(name)
                                },
                            )
                        }
                    }
                }
            }
            if (subtitle.isNotEmpty()) {
                Text(
                    subtitle,
                    color = Vleer.textSecondary,
                    style = Type.subtext.copy(lineBreak = LineBreak.Heading),
                    textAlign = TextAlign.Center,
                )
            }
            if (badges != null) SourceBadgeRow(badges, large = true)
        }
    }
}

private fun summary(songs: List<SongInfo>, known: Int = songs.size): String {
    val total = songs.sumOf { it.durationMs.toLong() }
    val base = count(if (songs.isEmpty()) known else songs.size, "song")
    return if (total > 0) "$base · ${formatTotal(total)}" else base
}

@Composable
private fun SongCollection(
    title: String,
    songs: List<SongInfo>,
    more: Target?,
    sort: SortState? = null,
    playlistId: String? = null,
    playBar: Boolean = true,
    sections: (LazyListScope.() -> Unit)? = null,
    tracks: List<AlbumTrack>? = null,
    header: @Composable () -> Unit,
) {
    val playback by Engine.player.playback.collectAsState()
    val shown = if (sort == null) songs else arranged(songs, sort.order, ::songFields)
    val state = rememberLazyListState()
    val scrolled by rememberScrolled(state)
    Screen(
        title,
        scrolled,
        actions = {
            if (sort != null) SortButton(sort)
            if (more != null) MoreButton(more)
        },
    ) { padding ->
        LazyColumn(Modifier.fillMaxSize(), state, contentPadding = padding) {
            item {
                Column(
                    Modifier.padding(bottom = if (!playBar && sections != null) 0.dp else Vleer.gap),
                    verticalArrangement = Arrangement.spacedBy(Vleer.gap),
                ) {
                    header()
                    if (playBar) {
                        Row(
                            Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(Vleer.gap, Alignment.CenterHorizontally),
                        ) {
                            CircleButton(R.drawable.ic_shuffle) {
                                if (tracks != null) {
                                    playTracks(tracks, shuffled = true)
                                } else if (shown.isNotEmpty()) {
                                    Engine.player.shuffle(shown)
                                }
                            }
                            VButton(
                                "Play",
                                R.drawable.ic_play,
                                Modifier.width(160.dp),
                                Variant.ACCENT,
                                shown.isNotEmpty() || !tracks.isNullOrEmpty(),
                            ) { if (tracks != null) playTracks(tracks) else Engine.player.play(shown, 0) }
                            DownloadButton(remember(songs) { songs.map { it.id } })
                        }
                    } else if (sections == null) {
                        SectionTitle("Songs", Modifier.padding(horizontal = Vleer.margin))
                    }
                }
            }
            if (sections != null) {
                sections()
                item { SectionTitle("Songs", Modifier.padding(horizontal = Vleer.margin, vertical = Vleer.gap)) }
            }
            if (tracks != null) {
                trackRows(tracks)
            } else {
                itemsIndexed(shown) { index, song ->
                    SongRow(
                        song,
                        playback.song?.id == song.id,
                        { Engine.player.play(shown, index) },
                        { Ui.menu = Target.Song(song, playlistId = playlistId) },
                        separator = index < shown.lastIndex,
                        topSeparator = index == 0,
                    )
                }
            }
        }
    }
}

@Composable
fun Album(id: String) {
    val (album, details, songs) = Store.watch { Store.album(id) }
    val source = Store.watch { Store.catalogSource() }?.id
    val library by Engine.library.collectAsState()
    val apple = held("album-page:$id", source) { source?.let { Catalogs.libraryAlbum(it, id).getOrNull() } }
    val tracks = held("album-tracks:$id", apple, songs, library) { apple?.let { fill(id, it) } }
    val found = apple?.album?.takeIf { tracks != null }
    val artists = details?.artists?.takeIf { it.isNotEmpty() }
        ?: album?.artist.orEmpty().split(", ").filter { it.isNotEmpty() }
    val total = tracks?.sumOf {
        when (it) {
            is AlbumTrack.Owned -> it.song.durationMs.toLong()
            is AlbumTrack.Missing -> it.item.durationMs.toLong()
        }
    } ?: songs.sumOf { it.durationMs.toLong() }
    val genres = found?.genres?.takeIf { it.isNotEmpty() } ?: details?.genres.orEmpty()
    val missing = tracks?.count { it is AlbumTrack.Missing } ?: 0
    val subtitle = listOfNotNull(
        found?.year ?: album?.year?.takeIf { it.isNotEmpty() },
        count(tracks?.size ?: songs.size, "song"),
        formatTotal(total).takeIf { total > 0 },
        genres.takeIf { it.isNotEmpty() }?.joinToString(", "),
        "$missing not in your library".takeIf { missing > 0 },
    ).joinToString(" · ")
    SongCollection(
        album?.title.orEmpty(),
        songs,
        album?.let { Target.Album(it, ownPage = true) },
        tracks = tracks,
    ) {
        DetailHeader(
            found?.artwork ?: album?.imageId,
            album?.title.orEmpty(),
            subtitle,
            artists,
            badges = Store.watch { Store.badges(ItemKind.ALBUM, id, found != null) },
        )
    }
}

@Composable
private fun ReleaseRow(release: ArtistRelease, expanded: Boolean, toggle: () -> Unit) {
    val navigation = LocalNavigation.current
    val album = release.album
    val item = release.catalog
    val open: (() -> Unit)? = when {
        album != null -> ({ navigation.open("album", album.id) })
        item != null -> ({ navigation.openCatalog(item) })
        else -> null
    }
    val songCount = if (item == null) release.songs.size else item.trackCount?.toInt()
    val subtitle = listOfNotNull(release.year, songCount?.let { count(it, "song") }).joinToString(" · ")
    Row(
        Modifier.fillMaxWidth()
            .combinedClickable(onClick = toggle, onLongClick = album?.let { { Ui.menu = Target.Album(it) } })
            .padding(horizontal = Vleer.margin, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(Vleer.rowArt).clickable {
                if (item != null) {
                    Engine.playCatalog(item)
                } else if (release.songs.isNotEmpty()) {
                    Engine.player.play(release.songs, 0)
                }
            },
            contentAlignment = Alignment.Center,
        ) {
            Cover(album?.imageId ?: item?.artwork ?: release.songs.firstOrNull()?.imageId, Modifier.fillMaxSize())
            VIcon(R.drawable.ic_play, label = "Play")
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(
                release.title,
                Modifier.clickable(enabled = open != null) { open?.invoke() },
                color = Vleer.text,
                style = Type.body,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            BadgedLine(subtitle, release.badges)
        }
        VIcon(if (expanded) R.drawable.ic_arrow_down else R.drawable.ic_arrow_right, Vleer.textMuted)
    }
}

private fun LazyListScope.releaseSection(
    title: String,
    releases: List<ArtistRelease>,
    expanded: List<String>,
    loaded: Map<String, List<AlbumTrack>>,
    toggle: (String) -> Unit,
) {
    if (releases.isEmpty()) return
    item { SectionTitle(title, Modifier.padding(horizontal = Vleer.margin, vertical = Vleer.gap)) }
    releases.forEach { release ->
        val open = release.key in expanded
        item { ReleaseRow(release, open) { toggle(release.key) } }
        if (!open) return@forEach
        val tracks = loaded[release.key]
            ?: release.songs.map { AlbumTrack.Owned(it, false) }.takeIf { release.catalog == null }
        if (tracks == null) {
            item { Box(Modifier.padding(horizontal = Vleer.margin, vertical = Vleer.gapSmall)) { Note("Loading...") } }
        } else {
            trackRows(tracks)
        }
    }
}

@Composable
fun Artist(id: String, name: String) {
    val navigation = LocalNavigation.current
    val (info, songs, albums) = Store.watch { Store.artist(id, name) }
    val artist = info ?: ArtistInfo(id, name, null)
    val sort = rememberSort("artistSongs", SortKey.ADDED, SortKey.NAME, SortKey.ARTIST, SortKey.ALBUM, SortKey.RELEASE)
    val source = Store.watch { Store.catalogSource() }?.id
    val library by Engine.library.collectAsState()
    val catalogPage = held("artist-catalog:$id:$source:$library", songs) {
        val server = source ?: return@held null
        val page = Catalogs.libraryArtist(server, id).getOrNull()
        withContext(Dispatchers.IO) {
            val releases = runCatching { Engine.core.artistReleases(id, page) }
                .recoverCatching {
                    Log.w("vleer", "could not add the missing releases", it)
                    Engine.core.artistReleases(id, null)
                }
                .getOrNull()
            ArtistCatalogPageState(page, releases)
        }
    }
    val apple = catalogPage?.page
    val releases = catalogPage?.releases
    val top = matched(apple?.topSongs.orEmpty())
    var expanded by rememberSaveable(id) { mutableStateOf(listOf<String>()) }
    val all = releases?.let { it.discography + it.appearsOn }.orEmpty()
    expanded.forEach { open ->
        val release = all.firstOrNull { it.key == open } ?: return@forEach
        key(open) {
            LaunchedEffect(source, library, release) {
                val server = source ?: return@LaunchedEffect
                val album = release.album
                val item = release.catalog
                if (album != null) {
                    val page = Catalogs.libraryAlbum(server, album.id).getOrNull() ?: return@LaunchedEffect
                    fill(album.id, page)?.let { releaseTracks[open] = it }
                } else if (item != null) {
                    Catalogs.tracks(server, item)
                        .onSuccess { releaseTracks[open] = matchRows(it.orEmpty()) }
                        .onFailure { expanded = expanded - open }
                }
            }
        }
    }
    val toggle = { open: String -> expanded = if (open in expanded) expanded - open else expanded + open }
    val similar = apple?.similar.orEmpty()
    val sections: (LazyListScope.() -> Unit)? = if (source == null) {
        null
    } else {
        {
            if (top.isNotEmpty()) {
                item { SectionTitle("Top Songs", Modifier.padding(horizontal = Vleer.margin, vertical = Vleer.gap)) }
                trackRows(top)
            }
            releaseSection("Discography", releases?.discography.orEmpty(), expanded, releaseTracks, toggle)
            releaseSection("Appears On", releases?.appearsOn.orEmpty(), expanded, releaseTracks, toggle)
            if (similar.isNotEmpty()) {
                item {
                    Box(Modifier.padding(top = Vleer.gap)) {
                        Shelf("Similar Artists", similar, Store.watch { Store.catalogBadges() }) {
                            CatalogCard(it, Modifier.width(130.dp), badged = false)
                        }
                    }
                }
            }
        }
    }
    SongCollection(name, songs, Target.Artist(artist, ownPage = true), sort, playBar = false, sections = sections) {
        Column(
            verticalArrangement = Arrangement.spacedBy(Vleer.gap),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                verticalArrangement = Arrangement.spacedBy(Vleer.section),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                DetailHeader(
                    apple?.artwork ?: artist.imageId,
                    name,
                    "${count(songs.size, "song")} · ${count(albums.size, "album")}",
                    circular = true,
                    badges = Store.watch { Store.badges(ItemKind.ARTIST, id, apple != null) },
                )
                VButton("Play", R.drawable.ic_play, Modifier.width(160.dp), Variant.ACCENT, songs.isNotEmpty()) {
                    Engine.player.play(songs, 0)
                }
            }
            if (albums.isNotEmpty() && source == null) {
                val own = albums.map { album -> Store.watch { Store.badges(ItemKind.ALBUM, album.id) } }
                val title = sharedApple(own)
                Shelf("Albums", albums.zip(own), title) { (album, badges) ->
                    MediaCard(
                        album.imageId,
                        album.title,
                        album.year,
                        Modifier.width(130.dp),
                        onMenu = { Ui.menu = Target.Album(album) },
                        badges = badges.takeIf { title == null },
                    ) { navigation.open("album", album.id) }
                }
            }
        }
    }
}

private data class ArtistCatalogPageState(
    val page: CatalogArtistPage?,
    val releases: ArtistReleases?,
)

@Composable
fun Playlist(id: String) {
    val (playlist, songs) = Store.watch { Store.playlist(id) }
    val sort = rememberSort(
        "playlistSongs",
        SortKey.PLAYLIST,
        SortKey.ADDED,
        SortKey.NAME,
        SortKey.ARTIST,
        SortKey.ALBUM,
        SortKey.RELEASE,
    )
    SongCollection(
        playlist?.name.orEmpty(),
        songs,
        playlist?.let { Target.Playlist(it, ownPage = true) },
        sort,
        playlistId = id,
    ) {
        DetailHeader(
            playlist?.imageId,
            playlist?.name.orEmpty(),
            summary(songs, playlist?.songCount?.toInt() ?: 0),
            badges = Store.watch { Store.badges(ItemKind.PLAYLIST, id) },
        )
    }
}

@Composable
fun Genre(id: String, name: String) {
    val songs = Store.watch { Store.genre(id) }
    val genre = Store.watch { Store.genres() }.firstOrNull { it.id == id }
    val sort = rememberSort("genreSongs", SortKey.ADDED, SortKey.NAME, SortKey.ARTIST, SortKey.ALBUM, SortKey.RELEASE)
    SongCollection(name, songs, genre?.let { Target.Genre(it) }, sort) {
        DetailHeader(genre?.imageId, name, summary(songs))
    }
}

@Composable
fun CatalogPage(key: String) {
    val item = Catalogs.item(key) ?: return
    val source = Store.watch { Store.catalogSource() }?.id
    if (item.kind == ItemKind.ARTIST) {
        CatalogArtist(item, source)
        return
    }
    val loaded = held("catalog-tracks:$key", source) { source?.let { Catalogs.tracks(it, item) } }
    val items = loaded?.getOrNull()
    val status = when {
        loaded?.isFailure == true -> "Could not load this page"
        items == null -> "Loading..."
        else -> null
    }
    CatalogSongs(item, items.orEmpty(), status)
}

@Composable
private fun CatalogSongs(item: CatalogItem, items: List<CatalogItem>, status: String?) {
    val tracks = matched(items)
    val album = item.kind == ItemKind.ALBUM
    val total = items.sumOf { it.durationMs.toLong() }
    val subtitle = listOfNotNull(
        if (album) item.year else item.artist.takeIf { it.isNotEmpty() },
        status ?: count(items.size, "song"),
        formatTotal(total).takeIf { total > 0 },
        item.genres.takeIf { it.isNotEmpty() }?.joinToString(", "),
    ).joinToString(" · ")
    val state = rememberLazyListState()
    val scrolled by rememberScrolled(state)
    val navigation = LocalNavigation.current
    val credits = remember(item, items) {
        if (album && (items.isNotEmpty() || item.artists.isNotEmpty())) catalogCredits(item, items) else emptyList()
    }

    Screen(item.title, scrolled) { padding ->
        LazyColumn(Modifier.fillMaxSize(), state, contentPadding = padding) {
            item {
                Column(
                    Modifier.padding(bottom = Vleer.gap),
                    verticalArrangement = Arrangement.spacedBy(Vleer.gap),
                ) {
                    DetailHeader(
                        item.artwork,
                        item.title,
                        subtitle,
                        credits.map { it.name },
                        badges = Store.watch { Store.catalogBadges() },
                    )
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(Vleer.gap, Alignment.CenterHorizontally),
                    ) {
                        CircleButton(R.drawable.ic_shuffle) {
                            playTracks(tracks, shuffled = true)
                        }
                        VButton("Play", R.drawable.ic_play, Modifier.width(160.dp), Variant.ACCENT, tracks.isNotEmpty()) {
                            playTracks(tracks)
                        }
                    }
                }
            }
            trackRows(tracks)
        }
    }
}

@Composable
private fun CatalogArtist(item: CatalogItem, source: String?) {
    val navigation = LocalNavigation.current
    val state = rememberLazyGridState()
    val scrolled by rememberScrolled(state)
    val loaded = held("catalog-artist:${item.id}", source) { source?.let { Catalogs.artist(it, item.id) } }
    val page = loaded?.getOrNull()
    val albums = page?.releases.orEmpty()
    val status = when {
        loaded?.isFailure == true -> "Could not load this page"
        page == null -> "Loading..."
        else -> null
    }
    val top = matched(page?.topSongs.orEmpty())
    val badges = Store.watch { Store.catalogBadges() }

    Screen(item.title, scrolled) { padding ->
        LazyVerticalGrid(
            GridCells.Adaptive(150.dp),
            Modifier.fillMaxSize(),
            state,
            contentPadding = PaddingValues(
                start = Vleer.margin,
                end = Vleer.margin,
                top = padding.calculateTopPadding(),
                bottom = padding.calculateBottomPadding(),
            ),
            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
            verticalArrangement = Arrangement.spacedBy(Vleer.gap),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }) {
                Column(verticalArrangement = Arrangement.spacedBy(Vleer.section)) {
                    DetailHeader(
                        item.artwork ?: page?.artwork,
                        item.title,
                        status ?: count(albums.size, "album"),
                        circular = true,
                        badges = badges,
                    )
                    if (top.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(Vleer.gap)) {
                            SectionTitle("Top Songs")
                            Column(Modifier.bleed(Vleer.margin)) {
                                top.indices.forEach { TrackRow(top, it) }
                            }
                        }
                    }
                    if (albums.isNotEmpty()) SectionTitle("Discography", badges = badges)
                }
            }
            items(albums) { album ->
                MediaCard(
                    album.artwork,
                    album.title,
                    listOfNotNull(album.year, album.trackCount?.let { count(it.toInt(), "song") }).joinToString(" · "),
                ) { navigation.openCatalog(album) }
            }
            listOf("Appears On" to page?.appearsOn.orEmpty(), "Similar Artists" to page?.similar.orEmpty())
                .forEach { (title, found) ->
                    if (found.isEmpty()) return@forEach
                    item(span = { GridItemSpan(maxLineSpan) }) {
                        Box(Modifier.padding(top = Vleer.gap).bleed(Vleer.margin)) {
                            Shelf(title, found, Store.watch { Store.catalogBadges() }) {
                                CatalogCard(it, Modifier.width(130.dp), badged = false)
                            }
                        }
                    }
                }
        }
    }
}
