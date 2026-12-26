package com.vazorism.app.remote

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.Context
import android.content.Intent
import android.widget.RemoteViews
import com.vazorism.app.MainActivity
import com.vazorism.app.R

/**
 * 4x2 home-screen widget inside the ACTUAL Vertex app (`com.vazorism.app`).
 * Uses lightweight RemoteViews (zero foreground service, zero polling loop, zero Compose conflict).
 */
class VertexRemoteWidget : AppWidgetProvider() {
    override fun onUpdate(
        context: Context,
        appWidgetManager: AppWidgetManager,
        appWidgetIds: IntArray,
    ) {
        for (appWidgetId in appWidgetIds) {
            updateWidget(context, appWidgetManager, appWidgetId)
        }
    }

    companion object {
        fun updateWidget(
            context: Context,
            appWidgetManager: AppWidgetManager,
            appWidgetId: Int,
        ) {
            val prefs = context.getSharedPreferences("vertex_remote_widget", Context.MODE_PRIVATE)
            val pcName = prefs.getString("pc_name", "Vertex PC") ?: "Vertex PC"
            val status = prefs.getString("status", "Tap to open Remote") ?: "Tap to open Remote"
            val updatedMs = prefs.getLong("updated_ms", 0L)
            val ageText = if (updatedMs == 0L) {
                "Updated: never"
            } else {
                val secs = ((System.currentTimeMillis() - updatedMs) / 1000L).coerceAtLeast(0L)
                when {
                    secs < 60 -> "Updated: ${secs}s ago"
                    secs < 3600 -> "Updated: ${secs / 60}m ago"
                    else -> "Updated: ${secs / 3600}h ago"
                }
            }

            val views = RemoteViews(context.packageName, R.layout.vertex_remote_widget)
            views.setTextViewText(R.id.widget_title, pcName)
            views.setTextViewText(R.id.widget_status, status)
            views.setTextViewText(R.id.widget_age, ageText)

            val launchIntent = Intent(context, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
                putExtra("open_route", "/remote")
            }
            val pending = PendingIntent.getActivity(
                context,
                appWidgetId,
                launchIntent,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            views.setOnClickPendingIntent(R.id.widget_root, pending)
            appWidgetManager.updateAppWidget(appWidgetId, views)
        }
    }
}
