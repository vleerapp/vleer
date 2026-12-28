package app.vleerapp.vleer.playback

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.core.Store
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.vleer_ffi.AudioInfo
import uniffi.vleer_ffi.AudioStream
import uniffi.vleer_ffi.EventKind
import uniffi.vleer_ffi.PlaybackSource
import uniffi.vleer_ffi.SongInfo

data class Playback(
    val song: SongInfo? = null,
    val playing: Boolean = false,
    val loading: Boolean = false,
    val favorite: Boolean = false,
    val info: AudioInfo? = null,
    val failure: String? = null,
    val position: Double = 0.0,
) {
    val duration get() = (song?.durationMs ?: 0) / 1000.0
}

class VleerPlayer(private val context: Context) : SimpleBasePlayer(Looper.getMainLooper()) {
    private val core get() = Engine.core
    private val scope: CoroutineScope = MainScope()
    private val queue = Dispatchers.IO.limitedParallelism(1)
    private val handler = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(AudioManager::class.java)
    private val mutable = MutableStateFlow(Playback())
    val playback = mutable.asStateFlow()

    private var track: Track? = null
    private var generation = 0
    private var artwork: ByteArray? = null
    private var resumeOnFocus = false
    private var noisyRegistered = false
    private var advancing = false
    private var prefetched: Prepared? = null
    private var request = 0

    private class Prepared(val id: String, val source: PlaybackSource, val stream: AudioStream)

    private val focus = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(Attributes)
        .setOnAudioFocusChangeListener({ change ->
            when (change) {
                AudioManager.AUDIOFOCUS_LOSS -> pausePlayback()
                AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> if (playback.value.playing) {
                    pausePlayback()
                    resumeOnFocus = true
                }
                AudioManager.AUDIOFOCUS_GAIN -> if (resumeOnFocus) resumePlayback()
            }
        }, handler)
        .build()

    private val noisy = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = pausePlayback()
    }

    init {
        scope.launch {
            while (true) {
                delay(250)
                val active = track ?: continue
                if (!playback.value.playing) continue
                mutable.update { it.copy(position = active.position) }
                report()
            }
        }
    }

    fun play(songs: List<SongInfo>, index: Int) = change { core.queueSet(songs.map { it.id }, index.toUInt()) }

    fun playIds(ids: List<String>) = change { core.queueSet(ids, 0u) }

    fun shuffle(songs: List<SongInfo>) = change { core.queueSetShuffled(songs.map { it.id }) }

    fun jump(index: Int) {
        endCurrent()
        change { core.queueJump(index.toUInt()) }
    }

    fun next() {
        if (advancing) return
        endCurrent()
        change { core.queueAdvanceManual() }
    }

    fun previous() {
        if (advancing) return
        if (track != null && playback.value.position > 3) {
            seek(0.0)
            return
        }
        endCurrent()
        change { core.queueBackManual() }
    }

    fun position() = track?.position ?: playback.value.position

    fun bands(): FloatArray = Meter.bands()

    fun toggle() {
        if (playback.value.playing) pausePlayback() else resumePlayback()
    }

    fun seek(seconds: Double) {
        val active = track ?: return
        val state = playback.value
        val target = seconds.coerceIn(0.0, if (state.duration > 0) state.duration else seconds)
        active.seek(target)
        mutable.update { it.copy(position = target) }
        log(EventKind.SEEK)
        report()
        invalidateState()
    }

    fun toggleFavorite() {
        val song = playback.value.song ?: return
        val favorite = !playback.value.favorite
        mutable.update { it.copy(favorite = favorite) }
        scope.launch(queue) { runCatching { core.setSongFavorite(song.id, favorite) } }
    }

    fun libraryChanged() {
        scope.launch(queue) {
            val song = playback.value.song ?: return@launch
            val favorite = runCatching { core.songFavorite(song.id) }.getOrNull() ?: return@launch
            mutable.update { if (it.song?.id == song.id) it.copy(favorite = favorite) else it }
        }
    }

    fun normalizationChanged() {
        scope.launch {
            val song = playback.value.song ?: return@launch
            val source = withContext(Dispatchers.IO) { runCatching { core.playbackSource(song.id) }.getOrNull() }
            if (source != null && playback.value.song?.id == song.id) track?.gain = source.gain
        }
    }

    fun resumePlayback() {
        val state = playback.value
        val song = state.song ?: return
        if (track == null && !state.loading) {
            load(song)
            return
        }
        if (!requestFocus()) return
        track?.play()
        mutable.update { it.copy(playing = true) }
        log(EventKind.RESUME)
        report()
        invalidateState()
    }

    fun pausePlayback() {
        resumeOnFocus = false
        if (!playback.value.playing) return
        track?.pause()
        unregisterNoisy()
        mutable.update { it.copy(playing = false) }
        log(EventKind.PAUSE)
        report()
        invalidateState()
    }

    fun queueChanged() {
        if (track != null) prefetch()
    }

    private fun discardPrefetch() {
        prefetched?.stream?.close()
        prefetched = null
    }

    private fun prefetch() {
        val current = ++request
        scope.launch {
            delay(6000)
            if (current != request) return@launch
            val next = withContext(Dispatchers.IO) { runCatching { core.queuePeekNext() }.getOrNull() }
            if (current != request || prefetched?.id == next?.id) return@launch
            discardPrefetch()
            if (next == null) return@launch
            val ready = withContext(Dispatchers.IO) {
                runCatching { Prepared(next.id, core.playbackSource(next.id), core.openStream(next.id)) }.getOrNull()
            } ?: return@launch
            if (current == request) prefetched = ready else ready.stream.close()
        }
    }

    private fun change(pick: () -> SongInfo?) {
        scope.launch {
            val song = withContext(queue) { pick() }
            Store.reload("queue")
            if (song == null) stopPlayback() else load(song)
        }
    }

    private fun requestFocus(): Boolean {
        resumeOnFocus = false
        if (audio.requestAudioFocus(focus) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) return false
        if (!noisyRegistered) {
            context.registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
            noisyRegistered = true
        }
        return true
    }

    private fun unregisterNoisy() {
        if (!noisyRegistered) return
        context.unregisterReceiver(noisy)
        noisyRegistered = false
    }

    private fun stopPlayback() {
        generation++
        request++
        discardPrefetch()
        track?.cancel()
        track = null
        artwork = null
        unregisterNoisy()
        audio.abandonAudioFocusRequest(focus)
        mutable.value = Playback()
        report()
        invalidateState()
    }

    private fun load(song: SongInfo) {
        val current = ++generation
        track?.cancel()
        track = null
        artwork = null
        request++
        val ready = prefetched?.takeIf { it.id == song.id }
        if (ready != null) prefetched = null else discardPrefetch()
        val playing = requestFocus()
        mutable.value = Playback(song = song, playing = playing, loading = true)
        report()
        invalidateState()
        scope.launch {
            val favorite = withContext(Dispatchers.IO) { core.songFavorite(song.id) }
            val image = withContext(Dispatchers.IO) {
                song.imageId?.let { runCatching { core.image(it) }.getOrNull() }
            }
            val prepared = if (ready != null) {
                Result.success(ready.source to ready.stream)
            } else {
                withContext(Dispatchers.IO) {
                    runCatching { core.playbackSource(song.id) to core.openStream(song.id) }
                }
            }
            if (current != generation) {
                prepared.getOrNull()?.second?.close()
                return@launch
            }
            artwork = image
            Store.lyrics(song.id)
            prepared.onSuccess { (source, stream) ->
                track = Track(stream, source.gain, playback.value.playing) { finished, error ->
                    handler.post {
                        if (track !== finished) return@post
                        if (error == null) songEnded() else fail(error)
                    }
                }
                mutable.update { it.copy(loading = false, favorite = favorite, info = stream.info()) }
                core.logEvent(EventKind.PLAY, song.id, 0)
                prefetch()
            }.onFailure { error ->
                Log.w("vleer", "could not open ${song.id}", error)
                mutable.update { it.copy(loading = false, playing = false, failure = error.message) }
                if (error.message?.let(core::isUnavailable) == true) Engine.unavailable()
            }
            report()
            invalidateState()
        }
    }

    private fun fail(message: String) {
        track = null
        unregisterNoisy()
        audio.abandonAudioFocusRequest(focus)
        mutable.update { it.copy(playing = false, failure = message) }
        report()
        invalidateState()
    }

    private fun songEnded() {
        endCurrent()
        track = null
        advancing = true
        mutable.update { it.copy(loading = true) }
        val ended = generation
        scope.launch {
            val song = withContext(queue) { core.queueAdvanceAuto() }
            advancing = false
            Store.reload("queue")
            if (ended != generation) return@launch
            if (song != null) {
                load(song)
            } else {
                unregisterNoisy()
                audio.abandonAudioFocusRequest(focus)
                mutable.update { it.copy(playing = false, loading = false, position = 0.0) }
                report()
                invalidateState()
            }
        }
    }

    private fun report() {
        val state = playback.value
        core.reportPlayback(state.song?.id, state.position, !state.playing || state.loading)
    }

    private fun log(kind: EventKind) {
        val state = playback.value
        val song = state.song ?: return
        core.logEvent(kind, song.id, (state.position * 1000).toLong())
    }

    private fun endCurrent() {
        if (track != null) log(EventKind.STOP)
    }

    override fun getState(): State {
        val state = playback.value
        val builder = State.Builder()
            .setAvailableCommands(
                Player.Commands.Builder()
                    .addAll(
                        COMMAND_PLAY_PAUSE,
                        COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM,
                        COMMAND_SEEK_TO_NEXT,
                        COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                        COMMAND_SEEK_TO_PREVIOUS,
                        COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                        COMMAND_GET_CURRENT_MEDIA_ITEM,
                        COMMAND_GET_METADATA,
                        COMMAND_GET_TIMELINE,
                        COMMAND_STOP,
                        COMMAND_RELEASE,
                    )
                    .build(),
            )
            .setPlayWhenReady(state.playing, PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST)
        val song = state.song ?: return builder.setPlaybackState(STATE_IDLE).build()
        val metadata = MediaMetadata.Builder()
            .setTitle(song.title)
            .setArtist(song.artist)
            .setAlbumTitle(song.album)
        artwork?.let { metadata.setArtworkData(it, MediaMetadata.PICTURE_TYPE_FRONT_COVER) }
        val item = MediaItemData.Builder(song.id)
            .setMediaItem(MediaItem.Builder().setMediaId(song.id).setMediaMetadata(metadata.build()).build())
            .setDurationUs(song.durationMs * 1000L)
            .setIsSeekable(true)
            .build()
        return builder
            .setPlaylist(listOf(item))
            .setPlaybackState(if (state.loading) STATE_BUFFERING else STATE_READY)
            .setContentPositionMs { ((track?.position ?: state.position) * 1000).toLong() }
            .build()
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
        if (playWhenReady) resumePlayback() else pausePlayback()
        return Futures.immediateVoidFuture()
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        when (seekCommand) {
            COMMAND_SEEK_TO_NEXT, COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> next()
            COMMAND_SEEK_TO_PREVIOUS, COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> previous()
            else -> seek(positionMs / 1000.0)
        }
        return Futures.immediateVoidFuture()
    }

    override fun handleStop(): ListenableFuture<*> {
        pausePlayback()
        return Futures.immediateVoidFuture()
    }

    override fun handleRelease(): ListenableFuture<*> = Futures.immediateVoidFuture()
}
