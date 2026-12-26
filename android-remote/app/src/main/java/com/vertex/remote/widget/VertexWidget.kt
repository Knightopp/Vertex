package com.vertex.remote.widget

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
import com.vertex.remote.core.RemoteConfigStore
import com.vertex.remote.core.RemoteRouter
import org.json.JSONObject

class VertexWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget: GlanceAppWidget = VertexWidget()
}

class VertexWidget : GlanceAppWidget() {
    override suspend fun provideGlance(context: Context, id: GlanceId) {
        provideContent {
            val cfg = RemoteConfigStore(context)
            val ageText = if (cfg.lastUpdatedMs == 0L) {
                "never"
            } else {
                val secs = ((System.currentTimeMillis() - cfg.lastUpdatedMs) / 1000L).coerceAtLeast(0L)
                when {
                    secs < 60 -> "${secs}s ago"
                    secs < 3600 -> "${secs / 60}m ago"
                    else -> "${secs / 3600}h ago"
                }
            }
            WidgetBody(
                pcName = cfg.pcName,
                status = cfg.lastStatus,
                ageText = ageText,
                stats = cfg.lastStatsSummary,
            )
        }
    }
}

@Composable
private fun WidgetBody(pcName: String, status: String, ageText: String, stats: String) {
    Column(
        modifier = GlanceModifier.fillMaxSize().padding(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("$pcName · $status")
        Text("Updated: $ageText")
        Text(stats)
        Spacer(GlanceModifier.height(8.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Button(text = "Refresh", onClick = actionRunCallback<RefreshStatsAction>())
            Button(text = "Lock", onClick = actionRunCallback<LockPcAction>())
        }
    }
}

class RefreshStatsAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val cfg = RemoteConfigStore(context)
        val (res, route) = RemoteRouter.sendCommand(cfg, "get_stats")
        cfg.lastUpdatedMs = System.currentTimeMillis()
        if (res.ok && res.verifiedPcSignature) {
            val summary = try {
                val o = JSONObject(res.dataJson)
                val cpu = o.optDouble("cpu_percent", 0.0).toInt()
                val ramUsed = o.optLong("ram_used_mb", 0L) / 1024
                val ramTotal = o.optLong("ram_total_mb", 0L) / 1024
                val bat = if (o.isNull("battery_percent")) "AC" else "${o.optInt("battery_percent")}%"
                "CPU $cpu% · RAM ${ramUsed}/${ramTotal}GB · $bat"
            } catch (_: Exception) {
                "Stats received"
            }
            cfg.lastStatus = "Online (${route.uppercase()})"
            cfg.lastStatsSummary = summary
            cfg.appendLog("OK get_stats [$route] (widget)")
        } else {
            cfg.lastStatus = res.errorCode ?: "Offline"
            cfg.appendLog("ERR get_stats [$route]: ${res.errorCode}")
        }
        VertexWidget().updateAll(context)
    }
}

class LockPcAction : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val cfg = RemoteConfigStore(context)
        val (res, route) = RemoteRouter.sendCommand(cfg, "lock")
        cfg.lastUpdatedMs = System.currentTimeMillis()
        if (res.ok && res.verifiedPcSignature) {
            cfg.lastStatus = "Locked (${route.uppercase()})"
            cfg.appendLog("OK lock [$route] (widget)")
        } else {
            cfg.lastStatus = res.errorCode ?: "Offline"
            cfg.appendLog("ERR lock [$route]: ${res.errorCode}")
        }
        VertexWidget().updateAll(context)
    }
}
