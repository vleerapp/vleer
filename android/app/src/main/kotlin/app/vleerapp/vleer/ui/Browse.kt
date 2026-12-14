package app.vleerapp.vleer.ui

import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.geometry.Offset
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.foundation.background
import androidx.compose.animation.core.animate
import androidx.annotation.DrawableRes
import androidx.compose.foundation.clickable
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
import androidx.compose.runtime.mutableStateOf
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.min
import androidx.compose.ui.unit.sp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.LIMIT
import app.vleerapp.vleer.core.Store
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.DownloadState
import uniffi.vleer_ffi.GenreInfo
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.RecentInfo
import uniffi.vleer_ffi.SongInfo
import uniffi.vleer_ffi.SongOrder
import java.text.Normalizer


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
    CircleButton(R.drawable.ic_dots, width = 44.dp, modifier = Modifier.size(44.dp)) { Ui.menu = target }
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
            if (root && bare) Box(Modifier.align(Alignment.Center)) { empty?.invoke() }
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
                    PageTitle(title, Modifier.padding(horizontal = inset).padding(bottom = Vleer.gapSmall))
                    if (reveal > 0f || pinned) {
                        val fraction = if (pinned) 1f else reveal
                        SearchField(
                            search,
                            prompt,
                            { search = it },
                            Modifier.padding(horizontal = inset).padding(vertical = Vleer.gapSmall * fraction),
                            reveal = fraction,
                        ) { focused = it }
                    }
                }
            }
            if (bare && !root) full { empty?.invoke() }
            if (bar != null && !bare) {
                full { bar(visible, Modifier.padding(horizontal = inset).padding(top = Vleer.gapSmall, bottom = if (grid) 0.dp else 12.dp)) }
            }
            grouped.forEachIndexed { section, group ->
                group.letter?.let { name ->
                    full {
                        Text(
                            name,
                            Modifier.fillMaxWidth().padding(horizontal = inset)
                                .padding(top = if (section == 0 && bar == null) Vleer.gapSmall else 24.dp)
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
            dots = Vleer.text,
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
        MediaCard(album.imageId, album.title, album.artist, onMenu = { Ui.menu = Target.Album(album) }) {
            navigation.open("album", album.id)
        }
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

@Composable
fun Home() {
    val navigation = LocalNavigation.current
    val played = Store.watch { Store.played() }
    val added = Store.watch { Store.added() }
    val state = rememberLazyListState()

    Screen(
        "Home",
        root = true,
        actions = { AppMenu() },
        overlay = {
            if (played.isEmpty() && added.isEmpty()) {
                EmptyState(
                    R.drawable.ic_home,
                    "Nothing here yet",
                    "Add a music folder or a server in Settings.",
                    Modifier.align(Alignment.Center),
                )
            }
        },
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
            listOf("Recently Played" to played, "Recently Added" to added).forEach { (title, items) ->
                if (items.isEmpty()) return@forEach
                item {
                    Column(verticalArrangement = Arrangement.spacedBy(Vleer.gap)) {
                        SectionTitle(title, Modifier.padding(horizontal = Vleer.margin))
                        val row = rememberLazyListState()
                        LazyRow(
                            state = row,
                            contentPadding = PaddingValues(horizontal = Vleer.margin),
                            horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
                            flingBehavior = rememberSnapFlingBehavior(row, SnapPosition.Start),
                        ) {
                            items(items) { entry ->
                                MediaCard(
                                    entry.imageId,
                                    entry.title,
                                    entry.artist,
                                    Modifier.width(156.dp),
                                    onMenu = { Ui.menu = entry.target() },
                                ) {
                                    if (entry.isAlbum) {
                                        navigation.open("album", entry.id)
                                    } else {
                                        Engine.player.playIds(listOf(entry.id))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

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

    Screen(
        "Library",
        root = true,
        actions = { AppMenu() },
        overlay = {
            if (recent.isEmpty() && added.isEmpty()) {
                EmptyState(
                    R.drawable.ic_library,
                    "Nothing here yet",
                    "Add a music folder or a server in Settings.",
                    Modifier.align(Alignment.Center),
                )
            }
        },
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
            if (recent.isNotEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }) { SectionTitle("Recently Added") }
            }
            items(recent, key = { it.kind + it.id }) { entry ->
                val playlist = entry.kind == "Playlist"
                MediaCard(
                    entry.imageId,
                    entry.title,
                    if (playlist) "Playlist" else entry.subtitle,
                    onMenu = {
                        Ui.menu = if (playlist) {
                            Target.Playlist(PlaylistInfo(entry.id, entry.title, entry.imageId, 0))
                        } else {
                            Target.Album(AlbumInfo(entry.id, entry.title, entry.subtitle, entry.imageId, null))
                        }
                    },
                ) { navigation.open(if (playlist) "playlist" else "album", entry.id) }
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
) {
    val navigation = LocalNavigation.current
    val scope = rememberCoroutineScope()
    var choosing by remember { mutableStateOf(false) }
    fun open(name: String) {
        scope.launch {
            val artist = withContext(Dispatchers.IO) { runCatching { Engine.core.artistByName(name) }.getOrNull() }
            if (artist != null) navigation.open("artist", artist.id, artist.name)
        }
    }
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
                        Modifier.clickable { if (artists.size == 1) open(artists.first()) else choosing = true },
                        color = Vleer.text,
                        style = heading,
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
                    Modifier.padding(bottom = Vleer.gap),
                    verticalArrangement = Arrangement.spacedBy(Vleer.gap),
                ) {
                    header()
                    if (playBar) {
                        Row(
                            Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(Vleer.gap, Alignment.CenterHorizontally),
                        ) {
                            CircleButton(R.drawable.ic_shuffle) {
                                if (shown.isNotEmpty()) Engine.player.shuffle(shown)
                            }
                            VButton(
                                "Play",
                                R.drawable.ic_play,
                                Modifier.width(160.dp),
                                Variant.ACCENT,
                                shown.isNotEmpty(),
                            ) { Engine.player.play(shown, 0) }
                            DownloadButton(remember(songs) { songs.map { it.id } })
                        }
                    } else {
                        SectionTitle("Songs", Modifier.padding(horizontal = Vleer.margin))
                    }
                }
            }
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

@Composable
fun Album(id: String) {
    val (album, details, songs) = Store.watch { Store.album(id) }
    val artists = details?.artists?.takeIf { it.isNotEmpty() }
        ?: album?.artist.orEmpty().split(", ").filter { it.isNotEmpty() }
    val subtitle = listOfNotNull(
        album?.year?.takeIf { it.isNotEmpty() },
        summary(songs),
        details?.genres?.takeIf { it.isNotEmpty() }?.joinToString(", "),
    ).joinToString(" · ")
    SongCollection(album?.title.orEmpty(), songs, album?.let { Target.Album(it, ownPage = true) }) {
        DetailHeader(album?.imageId, album?.title.orEmpty(), subtitle, artists)
    }
}

@Composable
fun Artist(id: String, name: String) {
    val navigation = LocalNavigation.current
    val (info, songs, albums) = Store.watch { Store.artist(id, name) }
    val artist = info ?: ArtistInfo(id, name, null)
    val sort = rememberSort("artistSongs", SortKey.ADDED, SortKey.NAME, SortKey.ARTIST, SortKey.ALBUM, SortKey.RELEASE)
    SongCollection(name, songs, Target.Artist(artist, ownPage = true), sort, playBar = false) {
        Column(
            verticalArrangement = Arrangement.spacedBy(Vleer.section),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            DetailHeader(
                artist.imageId,
                name,
                "${count(songs.size, "song")} · ${count(albums.size, "album")}",
                circular = true,
            )
            VButton("Play", R.drawable.ic_play, Modifier.width(160.dp), Variant.ACCENT, songs.isNotEmpty()) {
                Engine.player.play(songs, 0)
            }
            if (albums.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(Vleer.gap)) {
                    SectionTitle("Albums", Modifier.padding(horizontal = Vleer.margin))
                    val row = rememberLazyListState()
                    LazyRow(
                        state = row,
                        contentPadding = PaddingValues(horizontal = Vleer.margin),
                        horizontalArrangement = Arrangement.spacedBy(Vleer.gap),
                        flingBehavior = rememberSnapFlingBehavior(row, SnapPosition.Start),
                    ) {
                        items(albums, key = { it.id }) { album ->
                            MediaCard(
                                album.imageId,
                                album.title,
                                album.year,
                                Modifier.width(130.dp),
                                onMenu = { Ui.menu = Target.Album(album) },
                            ) { navigation.open("album", album.id) }
                        }
                    }
                }
            }
        }
    }
}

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
