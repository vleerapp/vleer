package app.vleerapp.vleer.ui

import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.geometry.Offset
import androidx.compose.material3.DropdownMenu
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.Box
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.vleerapp.vleer.R
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import uniffi.vleer_ffi.AlbumInfo
import uniffi.vleer_ffi.ArtistInfo
import uniffi.vleer_ffi.CatalogItem
import uniffi.vleer_ffi.GenreInfo
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.PlaylistInfo
import uniffi.vleer_ffi.SongInfo
import uniffi.vleer_ffi.Suggest
import uniffi.vleer_ffi.VleerCore
import java.io.ByteArrayOutputStream

sealed interface Target {
    data class Song(val song: SongInfo, val queueIndex: Int? = null, val playlistId: String? = null) : Target
    data class Album(val album: AlbumInfo, val ownPage: Boolean = false) : Target
    data class Artist(val artist: ArtistInfo, val ownPage: Boolean = false) : Target
    data class Playlist(val playlist: PlaylistInfo, val ownPage: Boolean = false) : Target
    data class Genre(val genre: GenreInfo) : Target
    data class Missing(val item: CatalogItem) : Target
}

sealed interface Prompt {
    data class Create(val adding: Target?) : Prompt
    data class Rename(val playlist: PlaylistInfo) : Prompt
    data object SaveQueue : Prompt
}

object Ui {
    var touch = Offset.Zero
    var menu by mutableStateOf<Target?>(null)
    var prompt by mutableStateOf<Prompt?>(null)
    var cover by mutableStateOf<String?>(null)
}

fun stub(id: String, title: String = "", artist: String = "", imageId: String? = null) =
    SongInfo(id, title, artist, null, null, 0, imageId)

private fun VleerCore.songsOf(target: Target): List<SongInfo> = when (target) {
    is Target.Song -> listOf(target.song)
    is Target.Album -> albumSongs(target.album.id)
    is Target.Artist -> artistSongs(target.artist.id)
    is Target.Playlist -> playlistSongs(target.playlist.id)
    is Target.Genre -> genreSongs(target.genre.id)
    is Target.Missing -> listOf(stub(saveCatalogSong(target.item.id)))
}

private fun VleerCore.syncSaved(target: Target) {
    if (target is Target.Missing) catalogSource()?.let { syncServer(it.id) }
}

private fun VleerCore.addTarget(playlistId: String, target: Target) {
    val ids = songsOf(target).map { it.id }
    if (ids.isNotEmpty()) addToPlaylist(playlistId, ids)
    syncSaved(target)
}

private class Entry(
    val title: String,
    val icon: Int,
    val destructive: Boolean = false,
    val section: Boolean = false,
    val keep: Boolean = false,
    val run: () -> Unit,
)

private class Navigate(val open: (Array<out String>) -> Unit, val back: () -> Unit)

private fun VleerCore.entries(target: Target, navigate: Navigate, pick: () -> Unit): List<Entry> {
    val entries = mutableListOf<Entry>()
    var section = false
    fun add(title: String, icon: Int, destructive: Boolean = false, keep: Boolean = false, run: () -> Unit) {
        entries += Entry(title, icon, destructive, section && entries.isNotEmpty(), keep, run)
        section = false
    }
    fun divide() {
        section = true
    }
    fun withSongs(action: VleerCore.(List<String>) -> Unit) = Engine.perform {
        val ids = songsOf(target).map { it.id }
        if (ids.isNotEmpty()) action(ids)
    }
    fun download(kind: ItemKind, id: String) {
        downloadMenu(kind, id).download?.let {
            add(it, R.drawable.ic_download) {
                Engine.perform { download(kind, id) }
                Engine.trackDownloads()
            }
        }
    }
    fun removeDownload(kind: ItemKind, id: String) {
        downloadMenu(kind, id).remove?.let {
            add(it, R.drawable.ic_download_off, destructive = true) { Engine.perform { removeDownload(kind, id) } }
        }
    }
    fun queueItems() {
        add("Play Next", R.drawable.ic_play_next) { withSongs { queueSongsNext(it) } }
        add("Add to Queue", R.drawable.ic_play_last) { withSongs { queueSongsLast(it) } }
    }
    fun playlistItem() {
        add("Add to Playlist", R.drawable.ic_playlist, keep = true, run = pick)
    }
    fun favoritePin(kind: ItemKind, id: String, favorite: Boolean = true) {
        val state = itemState(kind, id)
        if (favorite) {
            add(
                if (state.favorite) "Unfavorite" else "Favorite",
                if (state.favorite) R.drawable.ic_unfavorite else R.drawable.ic_favorite,
            ) { Engine.perform { setItemFavorite(kind, id, !state.favorite) } }
        }
        add(
            if (state.pinned) "Unpin" else "Pin",
            if (state.pinned) R.drawable.ic_unpin else R.drawable.ic_pin,
        ) { Engine.perform { setItemPinned(kind, id, !state.pinned) } }
    }
    fun suggestItems(id: String) {
        val state = suggestion(id)
        if (!state.available) return
        divide()
        fun option(choice: Suggest, title: String, undo: String, icon: Int) {
            val active = state.current == choice
            add(if (active) undo else title, icon) { Engine.perform { suggest(id, choice.takeIf { !active }) } }
        }
        option(Suggest.MORE, "Suggest More", "Undo Suggest More", R.drawable.ic_arrow_up)
        option(Suggest.LESS, "Suggest Less", "Undo Suggest Less", R.drawable.ic_arrow_down)
    }
    fun artistLinks(names: List<String>) {
        names.forEach { name ->
            add(if (names.size == 1) "Go to Artist" else "Go to $name", R.drawable.ic_artist) {
                Engine.openArtist(name, navigate.open)
            }
        }
    }

    when (target) {
        is Target.Song -> {
            val song = target.song
            download(ItemKind.SONG, song.id)
            queueItems()
            divide()
            playlistItem()
            divide()
            favoritePin(ItemKind.SONG, song.id)
            suggestItems(song.id)
            if (target.queueIndex == null) {
                divide()
                artistLinks(song.artist.split(", ").filter { it.isNotEmpty() })
                song.albumId?.let { album ->
                    add("Go to Album", R.drawable.ic_album) { navigate.open(arrayOf("album", album)) }
                }
            }
            target.playlistId?.let { playlist ->
                divide()
                add("Remove from Playlist", R.drawable.ic_x) { Engine.perform { removeFromPlaylist(playlist, song.id) } }
            }
            removeDownload(ItemKind.SONG, song.id)
            divide()
            val index = target.queueIndex
            if (index != null) {
                add("Remove from Queue", R.drawable.ic_x, destructive = true) {
                    Engine.perform { removeFromQueue(index.toUInt()) }
                }
            } else {
                add("Delete from Library", R.drawable.ic_trash, destructive = true) {
                    Engine.perform { removeFromLibrary(ItemKind.SONG, song.id) }
                }
            }
        }

        is Target.Album -> {
            val id = target.album.id
            download(ItemKind.ALBUM, id)
            queueItems()
            divide()
            playlistItem()
            divide()
            favoritePin(ItemKind.ALBUM, id)
            divide()
            artistLinks(runCatching { albumDetails(id).artists }.getOrDefault(emptyList()))
            divide()
            removeDownload(ItemKind.ALBUM, id)
            add("Delete from Library", R.drawable.ic_trash, destructive = true) {
                Engine.perform { removeFromLibrary(ItemKind.ALBUM, id) }
                if (target.ownPage) navigate.back()
            }
        }

        is Target.Artist -> {
            add("Play All Songs", R.drawable.ic_play) {
                Engine.perform {
                    val songs = songsOf(target)
                    if (songs.isNotEmpty()) Engine.player.play(songs, 0)
                }
            }
            divide()
            favoritePin(ItemKind.ARTIST, target.artist.id)
            if (!target.ownPage) {
                divide()
                add("Go to Albums", R.drawable.ic_album) {
                    navigate.open(arrayOf("artist", target.artist.id, target.artist.name))
                }
            }
        }

        is Target.Playlist -> {
            val playlist = target.playlist
            download(ItemKind.PLAYLIST, playlist.id)
            queueItems()
            divide()
            favoritePin(ItemKind.PLAYLIST, playlist.id, favorite = false)
            add("Rename Playlist", R.drawable.ic_properties) { Ui.prompt = Prompt.Rename(playlist) }
            add("Change Cover", R.drawable.ic_album) { Ui.cover = playlist.id }
            divide()
            playlistServers(playlist.id).forEach { server ->
                if (server.linked) {
                    add("Unlink from ${server.name}", R.drawable.ic_unlink) {
                        Engine.perform { unlinkPlaylist(playlist.id, server.id) }
                    }
                } else {
                    add("Upload to ${server.name}", R.drawable.ic_upload) {
                        Engine.perform { uploadPlaylist(playlist.id, server.id) }
                    }
                }
            }
            divide()
            add("Clear Playlist", R.drawable.ic_eraser) { Engine.perform { clearPlaylist(playlist.id) } }
            divide()
            removeDownload(ItemKind.PLAYLIST, playlist.id)
            add("Delete Playlist", R.drawable.ic_trash, destructive = true) {
                Engine.perform { deletePlaylist(playlist.id) }
                if (target.ownPage) navigate.back()
            }
        }

        is Target.Missing -> {
            fun save(action: VleerCore.(String) -> Unit) = Engine.perform {
                songsOf(target).forEach { action(it.id) }
                syncSaved(target)
            }
            add("Add to Library", R.drawable.ic_plus) { save {} }
            divide()
            fun queue(action: VleerCore.(List<String>) -> Unit) = Engine.perform {
                val ids = catalogSongs(listOf(target.item)).filterNotNull().map { it.id }
                if (ids.isEmpty()) Engine.unavailable() else action(ids)
            }
            add("Play Next", R.drawable.ic_play_next) { queue { queueSongsNext(it) } }
            add("Add to Queue", R.drawable.ic_play_last) { queue { queueSongsLast(it) } }
            divide()
            playlistItem()
            divide()
            add("Favorite", R.drawable.ic_favorite) { save { setItemFavorite(ItemKind.SONG, it, true) } }
            add("Pin", R.drawable.ic_pin) { save { setItemPinned(ItemKind.SONG, it, true) } }
            suggestItems("catalog:${target.item.id}")
            divide()
            artistLinks(target.item.artists.map { it.name }.ifEmpty { listOf(target.item.artist).filter { it.isNotEmpty() } })
            if (!target.item.album.isNullOrEmpty()) {
                add("Go to Album", R.drawable.ic_album) { Engine.openAlbum(target.item, navigate.open) }
            }
        }

        is Target.Genre -> {
            add("Play", R.drawable.ic_play) {
                Engine.perform {
                    val songs = songsOf(target)
                    if (songs.isNotEmpty()) Engine.player.play(songs, 0)
                }
            }
            add("Shuffle", R.drawable.ic_shuffle) {
                Engine.perform {
                    val songs = songsOf(target)
                    if (songs.isNotEmpty()) Engine.player.shuffle(songs)
                }
            }
            divide()
            queueItems()
        }
    }
    return entries
}

@Composable
fun MenuPopup(open: (Array<out String>) -> Unit, back: () -> Unit) {
    val scope = rememberCoroutineScope()
    var shown by remember { mutableStateOf<Target?>(null) }
    Ui.menu?.let { shown = it }
    val target = shown ?: return
    val close = { Ui.menu = null }
    val screen = LocalWindowInfo.current.containerSize.width
    val at = with(LocalDensity.current) {
        val edge = Vleer.margin.roundToPx()
        val half = 22.dp.roundToPx()
        val x = (Ui.touch.x.toInt() - half).coerceIn(edge, maxOf(edge, screen - edge - 300.dp.roundToPx()))
        IntOffset(x, Ui.touch.y.toInt() - half)
    }

    Box(Modifier.offset { at }.size(44.dp)) {
        DropdownMenu(Ui.menu != null, close, Modifier.flush().width(300.dp), containerColor = Vleer.element) {
            var picking by remember(target) { mutableStateOf(false) }
            val entries = remember(target) {
                runCatching {
                    Engine.core.entries(target, Navigate({ parts -> scope.launch { open(parts) } }, { scope.launch { back() } })) {
                        picking = true
                    }
                }.getOrDefault(emptyList())
            }
            if (picking) {
                Store.playlists().forEach { playlist ->
                    MenuEntry(playlist.name, R.drawable.ic_playlist) {
                        close()
                        Engine.perform { addTarget(playlist.id, target) }
                    }
                }
                MenuEntry("Create Playlist", R.drawable.ic_plus) {
                    close()
                    Ui.prompt = Prompt.Create(target)
                }
            } else {
                entries.forEach { entry ->
                    if (entry.section) MenuSeparator()
                    MenuEntry(entry.title, entry.icon, color = if (entry.destructive) Vleer.destructive else Vleer.text) {
                        if (!entry.keep) close()
                        scope.launch(Dispatchers.IO) { entry.run() }
                    }
                }
            }
        }
    }
}

@Composable
fun PromptDialog(open: (Array<out String>) -> Unit) {
    val scope = rememberCoroutineScope()
    val prompt = Ui.prompt ?: return
    var name by remember(prompt) { mutableStateOf((prompt as? Prompt.Rename)?.playlist?.name.orEmpty()) }
    val focus = remember { FocusRequester() }
    val (title, action) = when (prompt) {
        is Prompt.Create -> "Create Playlist" to "Create"
        is Prompt.Rename -> "Rename Playlist" to "Rename"
        Prompt.SaveQueue -> "Save Queue as Playlist" to "Save"
    }
    val confirm = {
        Ui.prompt = null
        val trimmed = name.trim()
        val chosen = trimmed.ifEmpty { "New Playlist" }
        Engine.perform {
            when (prompt) {
                is Prompt.Create -> {
                    val playlist = createPlaylist(chosen)
                    val target = prompt.adding
                    if (target == null) {
                        scope.launch { open(arrayOf("playlist", playlist.id)) }
                    } else {
                        addTarget(playlist.id, target)
                    }
                }

                is Prompt.Rename -> if (trimmed.isNotEmpty()) renamePlaylist(prompt.playlist.id, trimmed)
                Prompt.SaveQueue -> saveQueueAsPlaylist(chosen)
            }
        }
    }
    AlertDialog(
        onDismissRequest = { Ui.prompt = null },
        containerColor = Vleer.element,
        title = { Text(title, style = Type.sectionTitle) },
        text = {
            BasicTextField(
                name,
                { name = it },
                Modifier.fillMaxWidth().focusRequester(focus).separator().padding(vertical = 12.dp),
                textStyle = Type.body.copy(color = Vleer.text),
                singleLine = true,
                cursorBrush = SolidColor(Vleer.accent),
                decorationBox = { field ->
                    if (name.isEmpty()) Line("Name", Vleer.textSecondary)
                    field()
                },
            )
            LaunchedEffect(Unit) { focus.requestFocus() }
        },
        confirmButton = { TextButton(confirm) { Text(action, style = Type.body) } },
        dismissButton = { TextButton({ Ui.prompt = null }) { Text("Cancel", style = Type.body) } },
    )
}

@Composable
fun CoverPicker() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var playlist by rememberSaveable { mutableStateOf<String?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri: Uri? ->
        val id = playlist ?: return@rememberLauncherForActivityResult
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch(Dispatchers.IO) {
            val jpeg = runCatching {
                val bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { decoder, info, _ ->
                    val largest = maxOf(info.size.width, info.size.height)
                    if (largest > 500) {
                        decoder.setTargetSize(
                            maxOf(1, info.size.width * 500 / largest),
                            maxOf(1, info.size.height * 500 / largest),
                        )
                    }
                    decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                }
                ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.JPEG, 90, it) }.toByteArray()
            }.getOrNull() ?: return@launch
            Engine.perform { setPlaylistCover(id, jpeg) }
        }
    }
    LaunchedEffect(Ui.cover) {
        val id = Ui.cover ?: return@LaunchedEffect
        playlist = id
        Ui.cover = null
        launcher.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }
}
