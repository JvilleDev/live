package com.jvilledev.live

import android.app.Application
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.FileProvider
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.lifecycle.viewmodel.compose.viewModel
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Looks for a new release once, when the app is opened. */
class UpdateViewModel(application: Application) : AndroidViewModel(application) {
    enum class Step { Offer, Downloading, Ready, Failed }

    val file = File(application.cacheDir, "updates/live-remote.apk")
    private var job: Job? = null

    var update by mutableStateOf<Update?>(null)
        private set
    var step by mutableStateOf(Step.Offer)
        private set
    var progress by mutableFloatStateOf(0f)
        private set

    init {
        viewModelScope.launch {
            val installed = application.packageManager.getPackageInfo(application.packageName, 0).versionName
            update = latestUpdate(installed.orEmpty())
            if (update == null) file.delete()
        }
    }

    fun download() {
        val wanted = update ?: return
        step = Step.Downloading
        progress = 0f
        job = viewModelScope.launch {
            step = try {
                downloadUpdate(wanted, file) { progress = it }
                Step.Ready
            } catch (_: IOException) {
                Step.Failed
            }
        }
    }

    fun dismiss() {
        job?.cancel()
        update = null
    }
}

/** Android's own installer asks once more, and for the permission to install if it lacks it. */
private fun install(context: Context, apk: File) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.updates", apk)
    val intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
    try {
        context.startActivity(intent)
    } catch (_: ActivityNotFoundException) {
    }
}

@Composable
fun UpdateDialog(model: UpdateViewModel) {
    val update = model.update ?: return
    val context = LocalContext.current
    val step = model.step
    AlertDialog(
        // A stray tap outside must not throw the download away.
        onDismissRequest = {},
        title = { Text("Update available") },
        text = {
            when (step) {
                UpdateViewModel.Step.Offer -> Text("Live Remote ${update.version} is out.")
                UpdateViewModel.Step.Downloading ->
                    LinearProgressIndicator(progress = { model.progress }, modifier = Modifier.fillMaxWidth())
                UpdateViewModel.Step.Ready -> Text("Live Remote ${update.version} is ready to install.")
                UpdateViewModel.Step.Failed -> Text("The download failed.")
            }
        },
        confirmButton = {
            when (step) {
                UpdateViewModel.Step.Offer -> TextButton(model::download) { Text("Download") }
                UpdateViewModel.Step.Downloading -> {}
                UpdateViewModel.Step.Ready -> TextButton({ install(context, model.file) }) { Text("Install") }
                UpdateViewModel.Step.Failed -> TextButton(model::download) { Text("Try again") }
            }
        },
        dismissButton = {
            TextButton(model::dismiss) { Text(if (step == UpdateViewModel.Step.Downloading) "Cancel" else "Later") }
        },
    )
}

@Composable
fun UpdateCheck() = UpdateDialog(viewModel())
