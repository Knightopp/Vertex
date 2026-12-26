package com.vertex.remote

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.glance.appwidget.updateAll
import com.vertex.remote.core.LanClient
import com.vertex.remote.core.PairingPayload
import com.vertex.remote.core.RemoteConfigStore
import com.vertex.remote.core.RemoteRouter
import com.vertex.remote.widget.VertexWidget
import kotlinx.coroutines.launch
import org.json.JSONObject

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val config = RemoteConfigStore(this)
        setContent {
            MaterialTheme(colorScheme = darkColorScheme()) {
                Surface(modifier = Modifier.fillMaxSize()) {
                    VertexRemoteApp(config)
                }
            }
        }
    }
}

@Composable
private fun VertexRemoteApp(config: RemoteConfigStore) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var isPaired by remember { mutableStateOf(config.isPaired) }
    var status by remember { mutableStateOf(config.lastStatus) }
    var stats by remember { mutableStateOf(config.lastStatsSummary) }
    var log by remember { mutableStateOf(config.getLog()) }
    var pairJson by remember { mutableStateOf("") }
    var confirmAction by remember { mutableStateOf<String?>(null) }
    var feedback by remember { mutableStateOf<String?>(null) }

    fun refreshUi() {
        status = config.lastStatus
        stats = config.lastStatsSummary
        log = config.getLog()
        scope.launch { VertexWidget().updateAll(context) }
    }

    fun runAction(action: String) {
        scope.launch {
            val (res, route) = RemoteRouter.sendCommand(config, action)
            config.lastUpdatedMs = System.currentTimeMillis()
            if (res.ok && res.verifiedPcSignature) {
                if (action == "get_stats") {
                    try {
                        val o = JSONObject(res.dataJson)
                        val cpu = o.optDouble("cpu_percent", 0.0).toInt()
                        val ramUsed = o.optLong("ram_used_mb", 0L) / 1024
                        val ramTotal = o.optLong("ram_total_mb", 0L) / 1024
                        val diskUsed = o.optLong("disk_used_gb", 0L)
                        val diskTotal = o.optLong("disk_total_gb", 0L)
                        val bat = if (o.isNull("battery_percent")) "AC" else "${o.optInt("battery_percent")}%"
                        config.lastStatsSummary = "CPU $cpu% · RAM ${ramUsed}/${ramTotal}GB · Disk ${diskUsed}/${diskTotal}GB · $bat"
                    } catch (_: Exception) {
                        config.lastStatsSummary = "Stats OK"
                    }
                }
                config.lastStatus = "Online (${route.uppercase()})"
                config.appendLog("OK $action [$route] (verified PC sig)")
                feedback = "$action succeeded via $route"
            } else {
                config.lastStatus = res.errorCode ?: "Error"
                config.appendLog("ERR $action [$route]: ${res.errorCode} ${res.errorMessage ?: ""}")
                feedback = "${res.errorCode}: ${res.errorMessage ?: "failed"}"
            }
            refreshUi()
        }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text("Vertex Remote", style = MaterialTheme.typography.headlineMedium)

        if (!isPaired) {
            Text("Paste the pairing JSON from Vertex → Settings → Remote (expires in 2 min).")
            OutlinedTextField(
                value = pairJson,
                onValueChange = { pairJson = it },
                label = { Text("Pairing JSON") },
                modifier = Modifier.fillMaxWidth().height(160.dp),
            )
            Button(
                onClick = {
                    scope.launch {
                        try {
                            val payload = PairingPayload.fromJson(pairJson)
                            val (ok, msg) = LanClient.pair(payload, config.deviceId, "${Build.MANUFACTURER} ${Build.MODEL}")
                            if (ok) {
                                config.savePairing(payload)
                                isPaired = true
                                refreshUi()
                            }
                            feedback = msg
                        } catch (e: Exception) {
                            feedback = "Invalid pairing JSON: ${e.message}"
                        }
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Pair with PC") }
        } else {
            Card(modifier = Modifier.fillMaxWidth()) {
                Column(modifier = Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(config.pcName, style = MaterialTheme.typography.titleMedium)
                    Text("Status: $status")
                    Text(stats, style = MaterialTheme.typography.bodySmall)
                }
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                Button(onClick = { runAction("get_stats") }, modifier = Modifier.weight(1f)) { Text("Stats") }
                Button(onClick = { runAction("lock") }, modifier = Modifier.weight(1f)) { Text("Lock PC") }
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                OutlinedButton(onClick = { confirmAction = "sleep" }, modifier = Modifier.weight(1f)) { Text("Sleep") }
                OutlinedButton(onClick = { confirmAction = "restart" }, modifier = Modifier.weight(1f)) { Text("Restart") }
                OutlinedButton(onClick = { confirmAction = "shutdown" }, modifier = Modifier.weight(1f)) { Text("Shutdown") }
            }

            OutlinedButton(
                onClick = {
                    val launch = context.packageManager.getLaunchIntentForPackage("com.limelight")
                    if (launch != null) {
                        context.startActivity(launch)
                    } else {
                        context.startActivity(
                            Intent(Intent.ACTION_VIEW, Uri.parse("https://moonlight-stream.org/")),
                        )
                    }
                },
                modifier = Modifier.fillMaxWidth(),
            ) { Text("Live View (Moonlight — Full PC Control)") }

            TextButton(onClick = {
                config.clearPairing()
                isPaired = false
                refreshUi()
            }) { Text("Unpair PC") }

            Divider()
            Text("Command Log", style = MaterialTheme.typography.titleSmall)
            if (log.isEmpty()) Text("No commands yet.", style = MaterialTheme.typography.bodySmall)
            log.forEach { Text(it, style = MaterialTheme.typography.bodySmall) }
        }

        feedback?.let {
            Text(it, color = MaterialTheme.colorScheme.primary)
        }
    }

    confirmAction?.let { action ->
        AlertDialog(
            onDismissRequest = { confirmAction = null },
            title = { Text("Confirm ${action.replaceFirstChar { it.uppercase() }}?") },
            text = { Text("This power command executes immediately on your PC without force-closing apps (Phase 3 wires PC execution).") },
            confirmButton = {
                Button(onClick = {
                    confirmAction = null
                    runAction(action)
                }) { Text("Confirm") }
            },
            dismissButton = {
                TextButton(onClick = { confirmAction = null }) { Text("Cancel") }
            },
        )
    }
}
