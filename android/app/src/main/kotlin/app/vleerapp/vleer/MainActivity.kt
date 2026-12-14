package app.vleerapp.vleer

import android.Manifest
import android.app.Application
import android.content.ComponentName
import android.graphics.Color
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import app.vleerapp.vleer.core.Engine
import app.vleerapp.vleer.playback.PlaybackService
import app.vleerapp.vleer.ui.Root
import app.vleerapp.vleer.ui.Setup
import app.vleerapp.vleer.ui.Type
import app.vleerapp.vleer.ui.VIcon
import app.vleerapp.vleer.ui.Vleer
import app.vleerapp.vleer.ui.VleerTheme
import com.google.common.util.concurrent.ListenableFuture

class VleerApp : Application() {
    override fun onCreate() {
        super.onCreate()
        Engine.start(this)
    }
}

class MainActivity : ComponentActivity() {
    private var controller: ListenableFuture<MediaController>? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        volumeControlStream = AudioManager.STREAM_MUSIC
        enableEdgeToEdge(
            SystemBarStyle.dark(Color.TRANSPARENT),
            SystemBarStyle.dark(Color.TRANSPARENT),
        )
        setContent {
            VleerTheme {
                val failure = Engine.failure
                if (failure != null) {
                    StartupFailure(failure)
                } else {
                    var setup by rememberSaveable { mutableStateOf(Engine.needsSetup) }
                    if (setup) {
                        Setup {
                            Engine.finishSetup()
                            setup = false
                        }
                    } else {
                        Root()
                        DownloadPermission()
                    }
                }
            }
        }
    }

    override fun onRestart() {
        super.onRestart()
        Engine.refresh()
    }

    override fun onStart() {
        super.onStart()
        if (Engine.failure != null) return
        val token = SessionToken(this, ComponentName(this, PlaybackService::class.java))
        controller = MediaController.Builder(this, token).buildAsync()
    }

    override fun onStop() {
        controller?.let(MediaController::releaseFuture)
        controller = null
        super.onStop()
    }
}

@Composable
private fun DownloadPermission() {
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {}
    val activity by Engine.activity.collectAsState()
    val downloading = activity.pending.isNotEmpty()
    LaunchedEffect(downloading) {
        if (downloading && Build.VERSION.SDK_INT >= 33) launcher.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}

@Composable
private fun StartupFailure(message: String) {
    Column(
        Modifier.fillMaxSize().background(Vleer.background).padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        VIcon(R.drawable.ic_warning, Vleer.warning, 36.dp)
        Text("Vleer could not start", color = Vleer.text, style = Type.sectionTitle)
        Text(message, color = Vleer.textSecondary, style = Type.subtext, textAlign = TextAlign.Center)
    }
}
