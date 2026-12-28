package app.vleerapp.vleer.core

import android.os.Looper
import android.util.Log
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.yield
import uniffi.vleer_ffi.AlbumDetails
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.CatalogAlbumPage
import uniffi.vleer_ffi.CatalogArtistPage
import uniffi.vleer_ffi.CatalogItem
import uniffi.vleer_ffi.CatalogShelf
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.LyricsInfo
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.SongInfo
import uniffi.vleer_ffi.SongOrder
import uniffi.vleer_ffi.SourceBadges
import uniffi.vleer_ffi.VleerCore
import java.util.concurrent.ConcurrentHashMap

const val LIMIT = 20_000L

data class AlbumPage(val info: AlbumInfo?, val details: AlbumDetails?, val songs: List<SongInfo>)

data class ArtistPage(val info: ArtistInfo?, val songs: List<SongInfo>, val albums: List<AlbumInfo>)

data class PlaylistPage(val info: PlaylistInfo?, val songs: List<SongInfo>)

object Store {
    private class Slot(val load: VleerCore.() -> Any?, @Volatile var value: Any?) {
        @Volatile
        var used = 0L
    }

    private const val VISIBLE = 48
    private const val SETTLE = 250L

    private val unsourced = SourceBadges(emptyList(), "")

    private val slots = ConcurrentHashMap<String, Slot>()
    private val version = mutableIntStateOf(0)
    private val dirty = Channel<Unit>(Channel.CONFLATED)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    private val words = ConcurrentHashMap<String, Deferred<LyricsInfo?>>()
    private val fetching = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @Suppress("UNCHECKED_CAST")
    fun <T> peek(key: String, fallback: T, load: VleerCore.() -> T): T {
        val slot = slots[key] ?: run {
            val value = runCatching { Engine.core.load() }.getOrElse { return fallback }
            Slot(load, value).let { slots.putIfAbsent(key, it) ?: it }
        }
        if (Looper.myLooper() == Looper.getMainLooper()) slot.used = System.nanoTime()
        return slot.value as T
    }

    @Composable
    fun <T> read(key: String, fallback: T, load: VleerCore.() -> T): T {
        version.intValue
        return peek(key, fallback, load)
    }

    @Composable
    fun <T> live(key: String, interval: Long, fallback: T, load: VleerCore.() -> T): T {
        LaunchedEffect(key) {
            while (true) {
                reload(key)
                delay(interval)
            }
        }
        return read(key, fallback, load)
    }

    fun songs() = peek("songs", emptyList()) { songs(null, SongOrder.DEFAULT, true, 0, LIMIT) }

    fun albums() = peek("albums", emptyList()) { albums("", 0, LIMIT) }

    fun artists() = peek("artists", emptyList()) { artists("", 0, LIMIT) }

    fun playlists() = peek("playlists", emptyList()) { playlists("", 0, LIMIT) }

    fun genres() = peek("genres", emptyList()) { genres("") }

    fun ranks() = peek("ranks", emptyMap()) {
        libraryRecent(1_000_000).withIndex().associate { it.value.id to it.index }
    }

    fun dates() = peek("dates", emptyMap()) { songDates().associate { it.id to it.date } }

    fun recent() = peek("recent", emptyList()) {
        libraryRecent(200).filter { it.kind == "Album" }.take(60)
    }

    fun played() = peek("played", emptyList()) { recentlyPlayed(12) }

    fun added() = peek("added", emptyList()) { recentlyAdded(12) }

    fun queue() = peek("queue", null) { queueState() }

    fun servers() = peek("servers", emptyList()) { servers().map { it to serverState(it.id) } }

    fun catalogSource() = peek("catalog", null) { catalogSource() }

    fun badges(kind: ItemKind, id: String, apple: Boolean = false) =
        peek("badges:$kind:$id:$apple", unsourced) { sourceBadges(kind, id, apple) }

    fun catalogBadges() = peek("catalogBadges", unsourced) { catalogBadges() }

    fun album(id: String) = peek("album:$id", AlbumPage(null, null, emptyList())) {
        AlbumPage(albumInfo(id), albumDetails(id), albumSongs(id))
    }

    fun artist(id: String, name: String) = peek("artist:$id:$name", ArtistPage(null, emptyList(), emptyList())) {
        ArtistPage(artistByName(name), artistSongs(id), artistAlbums(id, false))
    }

    fun playlist(id: String) = peek("playlist:$id", PlaylistPage(null, emptyList())) {
        PlaylistPage(playlistInfo(id), playlistSongs(id))
    }

    fun genre(id: String) = peek("genre:$id", emptyList()) { genreSongs(id) }

    @Composable
    fun <T> watch(value: () -> T): T {
        version.intValue
        return value()
    }

    fun lyrics(id: String): Deferred<LyricsInfo?> {
        words[id]?.let { if (!it.isCompleted || it.getCompleted() != null) return it }
        return fetching.async { runCatching { Engine.core.lyrics(id) }.getOrNull() }.also { words[id] = it }
    }

    fun start() {
        prime()
        scope.launch {
            warm()
            for (signal in dirty) {
                delay(SETTLE)
                dirty.tryReceive()
                refresh()
                warm()
            }
        }
    }

    fun invalidate() {
        dirty.trySend(Unit)
    }

    fun reload(vararg keys: String) {
        scope.launch {
            if (keys.count(::update) > 0) publish()
        }
    }

    fun reloadPrefix(prefix: String) {
        scope.launch {
            if (slots.keys.filter { it.startsWith(prefix) }.count(::update) > 0) publish()
        }
    }

    private fun prime() {
        songs()
        albums()
        artists()
        playlists()
        genres()
        ranks()
        dates()
        recent()
        played()
        added()
        queue()
        servers()
        catalogSource()
        catalogBadges()
    }

    private fun update(key: String): Boolean {
        val slot = slots[key] ?: return false
        val next = runCatching { Engine.core.(slot.load)() }.getOrElse { return false }
        if (next == slot.value) return false
        slot.value = next
        return true
    }

    private suspend fun publish() = withContext(Dispatchers.Main) { version.intValue++ }

    private suspend fun refresh() {
        val (pages, top) = slots.entries.partition { ':' in it.key }
        val (visible, rest) = pages.sortedByDescending { it.value.used }
            .withIndex()
            .partition { it.index < VISIBLE && it.value.value.used > 0 }
        if ((top.map { it.key } + visible.map { it.value.key }).count(::update) > 0) publish()
        var changed = false
        for (page in rest) {
            if (!dirty.isEmpty) break
            if (update(page.value.key)) changed = true
            yield()
        }
        if (changed) publish()
    }

    private suspend fun warm() {
        prime()
        val pages = buildList<() -> Unit> {
            albums().forEach { add { album(it.id) } }
            artists().forEach { add { artist(it.id, it.name) } }
            playlists().forEach { add { playlist(it.id) } }
            genres().forEach { add { genre(it.id) } }
            songs().forEach { add { badges(ItemKind.SONG, it.id) } }
        }
        for (page in pages) {
            if (!dirty.isEmpty) return
            page()
            yield()
        }
        val images = buildList {
            played().forEach { add(it.imageId) }
            added().forEach { add(it.imageId) }
            albums().forEach { add(it.imageId) }
            artists().forEach { add(it.imageId) }
            playlists().forEach { add(it.imageId) }
            genres().forEach { add(it.imageId) }
            songs().forEach { add(it.imageId) }
        }
        for (id in images.filterNotNull().distinct()) {
            if (!dirty.isEmpty || Covers.full()) return
            Covers.load(id, large = false)
            yield()
        }
    }
}

object Catalogs {
    private val items = ConcurrentHashMap<String, CatalogItem>()
    private val loaded = ConcurrentHashMap<String, Any>()
    private val inFlight = ConcurrentHashMap<String, Deferred<Result<Any?>>>()
    private val requests = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var shelved by mutableStateOf<Pair<String, List<CatalogShelf>>?>(null)

    fun keep(item: CatalogItem) = "${item.kind.name}:${item.id}".also { items[it] = item }

    fun item(key: String) = items[key]

    @Composable
    fun shelves(): List<CatalogShelf> {
        val source = Store.watch { Store.catalogSource() }?.id
        LaunchedEffect(source) {
            if (source == null || shelved?.first == source) return@LaunchedEffect
            withContext(Dispatchers.IO) { runCatching { Engine.core.catalogShelves() }.getOrNull() }
                ?.let { shelved = source to it }
        }
        return shelved?.takeIf { it.first == source }?.second.orEmpty()
    }

    @Suppress("UNCHECKED_CAST")
    private suspend fun <T : Any> load(key: String, fetch: VleerCore.() -> T?): Result<T?> {
        (loaded[key] as T?)?.let { return Result.success(it) }
        val request = requests.async(start = kotlinx.coroutines.CoroutineStart.LAZY) {
            runCatching { Engine.core.fetch() as Any? }
        }
        val shared = inFlight.putIfAbsent(key, request) ?: request
        if (shared === request) request.start()
        return shared.await().map { value ->
            (value as T?)?.also { loaded[key] = it }
        }.also {
            inFlight.remove(key, shared)
        }
            .onFailure { Log.w("vleer", "could not load from the catalog", it) }
    }

    private fun tracksKey(source: String, item: CatalogItem) = "$source:${item.kind.name}:${item.id}"

    private fun searchKey(source: String, term: String) = "$source:search:$term"

    suspend fun tracks(source: String, item: CatalogItem) =
        load(tracksKey(source, item)) { catalogTracks(item.kind, item.id) }

    @Suppress("UNCHECKED_CAST")
    fun searched(source: String, term: String) = loaded[searchKey(source, term)] as List<CatalogItem>?

    suspend fun search(source: String, term: String) = load(searchKey(source, term)) { catalogSearch(term) }

    suspend fun artist(source: String, id: String): Result<CatalogArtistPage?> =
        load("$source:artist:$id") { catalogArtist(id) }

    suspend fun libraryArtist(source: String, id: String): Result<CatalogArtistPage?> =
        load("$source:library-artist:$id") { catalogLibraryArtist(id) }

    suspend fun libraryAlbum(source: String, id: String): Result<CatalogAlbumPage?> =
        load("$source:library-album:$id") { catalogLibraryAlbum(id) }

    fun preload(item: CatalogItem) {
        val source = Store.catalogSource()?.id ?: return
        requests.launch {
            if (item.kind == ItemKind.ARTIST) artist(source, item.id)
            else tracks(source, item)
        }
    }
}
