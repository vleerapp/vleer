package app.vleerapp.vleer.core

import android.content.Context
import android.content.SharedPreferences
import android.graphics.BitmapFactory
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import android.util.LruCache
import android.widget.Toast
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import app.vleerapp.vleer.playback.Bands
import app.vleerapp.vleer.playback.DownloadService
import app.vleerapp.vleer.playback.Equalizer
import app.vleerapp.vleer.playback.VleerPlayer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AppearanceInfo
import uniffi.vleer_ffi.CatalogItem
import uniffi.vleer_ffi.CoreEvent
import uniffi.vleer_ffi.CoreListener
import uniffi.vleer_ffi.DownloadActivity
import uniffi.vleer_ffi.ItemKind
import uniffi.vleer_ffi.LibraryPage
import uniffi.vleer_ffi.SecretVault
import uniffi.vleer_ffi.VleerCore
import uniffi.vleer_ffi.setApplePrompter
import uniffi.vleer_ffi.setSecretVault
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec


private val CatalogItem.isStation get() = kind == ItemKind.PLAYLIST && id.startsWith("ra.")

object Engine : CoreListener {
    lateinit var core: VleerCore
        private set
    lateinit var player: VleerPlayer
        private set
    lateinit var preferences: SharedPreferences
        private set

    val library = MutableStateFlow(0)
    val covers = MutableStateFlow(0)
    val activity = MutableStateFlow(DownloadActivity(emptyList(), null, 0f))
    val appearance = MutableStateFlow(AppearanceInfo(true, true, true, false, 1024u))

    var failure: String? = null
        private set

    var needsSetup = false
        private set

    private lateinit var context: Context
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var tracker: Job? = null

    fun start(context: Context) {
        this.context = context
        runCatching { open() }.onFailure { failure = it.message ?: it.toString() }
    }

    private fun open() {
        preferences = context.getSharedPreferences("vleer", Context.MODE_PRIVATE)
        setSecretVault(KeystoreVault(context))
        setApplePrompter(ApplePrompts)
        core = VleerCore(
            File(context.filesDir, "data").path,
            File(context.filesDir, "config").path,
            context.cacheDir.path,
            this,
        )
        appearance.value = core.appearance()
        loadEqualizer()
        needsSetup = !preferences.getBoolean("setup", false) &&
            core.servers().isEmpty() &&
            core.recentlyAdded(1L).isEmpty()
        Store.start()
        player = VleerPlayer(context)
        refresh()
    }

    fun finishSetup() {
        preferences.edit().putBoolean("setup", true).apply()
        needsSetup = false
    }

    fun refresh() {
        if (failure != null) return
        perform {
            resumeDownloads()
            rescan()
            refreshServers()
        }
        trackDownloads()
    }

    fun loadEqualizer() {
        val info = core.equalizer()
        Equalizer.bands = Bands(info.enabled, info.frequencies, info.gains, info.qValues)
    }

    fun perform(block: VleerCore.() -> Unit) {
        scope.launch {
            runCatching { core.block() }.onFailure {
                Log.w("vleer", "background operation failed", it)
            }
        }
    }

    fun playCatalog(item: CatalogItem) = perform {
        val songs = catalogPlayable(item)
        if (songs.isEmpty()) unavailable() else player.play(songs, 0)
    }

    private fun route(item: CatalogItem): Array<String> {
        val owned = runCatching { core.catalogOwned(item) }
            .onFailure { Log.w("vleer", "could not compare with the library", it) }
            .getOrNull()
        return when (owned) {
            is LibraryPage.Album -> arrayOf("album", owned.album.id)
            is LibraryPage.Artist -> arrayOf("artist", owned.artist.id, owned.artist.name)
            null -> arrayOf("catalog", Catalogs.keep(item))
        }
    }

    fun openCatalog(item: CatalogItem, open: (Array<out String>) -> Unit) {
        if (item.kind == ItemKind.SONG || item.isStation) return playCatalog(item)
        scope.launch {
            val parts = route(item)
            if (parts.firstOrNull() == "catalog") Catalogs.preload(item)
            withContext(Dispatchers.Main) { open(parts) }
        }
    }

    fun openAlbum(song: CatalogItem, open: (Array<out String>) -> Unit) {
        scope.launch {
            val album = runCatching { core.catalogSongAlbum(song) }
                .onFailure { Log.w("vleer", "could not look up the album", it) }.getOrNull() ?: return@launch
            openCatalog(album, open)
        }
    }

    fun openArtist(name: String, open: (Array<out String>) -> Unit) {
        scope.launch {
            val parts = runCatching {
                core.artistByName(name)?.let { arrayOf("artist", it.id, it.name) }
                    ?: core.catalogArtistNamed(name)?.let(::route)
            }.onFailure { Log.w("vleer", "could not look up the artist", it) }.getOrNull() ?: return@launch
            withContext(Dispatchers.Main) { open(parts) }
        }
    }

    fun unavailable() {
        scope.launch(Dispatchers.Main) { Toast.makeText(context, core.unavailableMessage(), Toast.LENGTH_LONG).show() }
    }

    fun setAppearance(value: AppearanceInfo) {
        appearance.value = value
        perform { setAppearance(value) }
    }

    @Synchronized
    fun trackDownloads() {
        if (tracker?.isActive == true) return
        tracker = scope.launch {
            var idle = 0
            while (idle < 4) {
                val next = runCatching { core.downloadActivity() }.getOrNull() ?: break
                val started = activity.value.pending.isEmpty() && next.pending.isNotEmpty()
                activity.value = next
                if (started) DownloadService.start(context)
                idle = if (next.pending.isEmpty()) idle + 1 else 0
                delay(250)
            }
        }
    }

    override fun onEvent(event: CoreEvent) {
        when (event) {
            CoreEvent.LIBRARY_CHANGED -> {
                library.update { it + 1 }
                Store.invalidate()
                if (::player.isInitialized) player.libraryChanged()
            }

            CoreEvent.DOWNLOADS_CHANGED -> {
                Store.reloadPrefix("downloadState:")
                trackDownloads()
            }

            CoreEvent.HOME_CHANGED -> Store.reload("played", "added")
            CoreEvent.COVERS_CHANGED -> covers.update { it + 1 }

            CoreEvent.SERVERS_CHANGED -> Store.reload("servers", "usage", "catalog", "catalogBadges")
            CoreEvent.QUEUE_CHANGED -> {
                Store.reload("queue")
                if (::player.isInitialized) scope.launch(Dispatchers.Main) { player.queueChanged() }
            }
            CoreEvent.LOUDNESS_CHANGED -> if (::player.isInitialized) player.normalizationChanged()
        }
    }
}

object Covers {
    private class Picture(val image: ImageBitmap)

    private const val THUMB = 400
    private const val FULL = 1280

    private val budget = (Runtime.getRuntime().maxMemory() / 4).toInt()
    private val thumbs = cache(budget)
    private val large = cache(budget / 4)
    private val loading = java.util.concurrent.ConcurrentHashMap<String, Deferred<ImageBitmap?>>()
    private val requests = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private fun cache(size: Int) = object : LruCache<String, Picture>(size) {
        override fun sizeOf(key: String, value: Picture) = value.image.asAndroidBitmap().allocationByteCount
    }

    fun cached(id: String, large: Boolean): ImageBitmap? =
        (if (large) this.large.get(id) ?: thumbs.get(id) else thumbs.get(id))?.image

    fun full() = thumbs.size() > thumbs.maxSize() * 9 / 10

    suspend fun load(id: String, large: Boolean): ImageBitmap? {
        val cache = if (large) this.large else thumbs
        cache.get(id)?.let { return it.image }
        val key = "${if (large) "large" else "thumb"}:$id"
        val request = loading[key] ?: synchronized(loading) {
            loading[key] ?: requests.async {
                runCatching { decode(id, if (large) FULL else THUMB) }.getOrNull()
                    ?.also { cache.put(id, Picture(it)) }
            }.also { loading[key] = it }
        }
        return try {
            request.await()
        } finally {
            loading.remove(key, request)
        }
    }

    private fun decode(id: String, limit: Int): ImageBitmap? {
        val data = Engine.core.image(id) ?: return null
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(data, 0, data.size, bounds)
        val longest = maxOf(bounds.outWidth, bounds.outHeight)
        val options = BitmapFactory.Options().apply {
            inSampleSize = Integer.highestOneBit(maxOf(1, longest / limit))
            val sampled = longest / inSampleSize
            if (sampled > limit) {
                inScaled = true
                inDensity = sampled
                inTargetDensity = limit
            }
        }
        return BitmapFactory.decodeByteArray(data, 0, data.size, options)?.asImageBitmap()
    }
}

private class KeystoreVault(context: Context) : SecretVault {
    private val preferences = context.getSharedPreferences("vleer_secrets", Context.MODE_PRIVATE)

    @Synchronized
    override fun save(id: String, secret: String): Boolean = runCatching {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(id.toByteArray())
        val sealed = cipher.iv + cipher.doFinal(secret.toByteArray())
        preferences.edit().putString(id, Base64.encodeToString(sealed, Base64.NO_WRAP)).commit()
    }.getOrDefault(false)

    @Synchronized
    override fun load(id: String): String? = runCatching {
        val sealed = Base64.decode(preferences.getString(id, null)!!, Base64.NO_WRAP)
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed, 0, IV_BYTES))
        cipher.updateAAD(id.toByteArray())
        String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES))
    }.getOrNull()

    @Synchronized
    override fun remove(id: String): Boolean = preferences.edit().remove(id).commit()

    private fun key(): SecretKey {
        val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    private companion object {
        const val PROVIDER = "AndroidKeyStore"
        const val ALIAS = "vleer_server_secrets"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
    }
}
