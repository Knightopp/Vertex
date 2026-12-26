package com.vertex.remote.spike

import android.content.Context
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.dp
import androidx.glance.Button
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.action.ActionParameters
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.action.ActionCallback
import androidx.glance.appwidget.action.actionRunCallback
import androidx.glance.appwidget.provideContent
import androidx.glance.appwidget.updateAll
import androidx.glance.layout.*
import androidx.glance.text.Text
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.net.HttpURLConnection
import java.net.URL
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

class SpikeWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget: GlanceAppWidget = SpikeWidget()
}

class SpikeWidget : GlanceAppWidget() {
    override suspend fun provideGlance(context: Context, id: GlanceId) {
        provideContent {
            val prefs = context.getSharedPreferences("spike", Context.MODE_PRIVATE)
            val status = prefs.getString("last_status", "Idle (not yet tested)") ?: "Idle"
            val ts = prefs.getString("last_ts", "never") ?: "never"
            WidgetContent(status, ts)
        }
    }
}

@Composable
private fun WidgetContent(status: String, ts: String) {
    Column(
        modifier = GlanceModifier.fillMaxSize().padding(12.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text("Vertex Spike (4x2)")
        Text("Status: $status")
        Text("Updated: $ts")
        Spacer(GlanceModifier.height(8.dp))
        Button(text = "Ping PC", onClick = actionRunCallback<PingAction>())
    }
}

class PingAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val prefs = context.getSharedPreferences("spike", Context.MODE_PRIVATE)
        val target = prefs.getString("pc_ip", "192.168.1.100:18443") ?: "192.168.1.100:18443"
        val stamp = SimpleDateFormat("HH:mm:ss", Locale.getDefault()).format(Date())

        val result = withContext(Dispatchers.IO) {
            try {
                val url = URL("http://$target/cmd")
                val conn = (url.openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    connectTimeout = 3000
                    readTimeout = 3000
                    doOutput = true
                    setRequestProperty("Content-Type", "application/json")
                }
                val body = """{"action":"ping","source":"widget","ts_ms":${System.currentTimeMillis()}}"""
                conn.outputStream.use { it.write(body.toByteArray()) }
                val code = conn.responseCode
                conn.disconnect()
                "OK ($code)"
            } catch (e: Exception) {
                "ERR: ${e.javaClass.simpleName}"
            }
        }

        prefs.edit()
            .putString("last_status", result)
            .putString("last_ts", stamp)
            .apply()
        SpikeWidget().updateAll(context)
    }
}
