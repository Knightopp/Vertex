package com.vertex.remote.spike

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val prefs = getSharedPreferences("spike", Context.MODE_PRIVATE)
        setContent {
            var ip by remember { mutableStateOf(prefs.getString("pc_ip", "192.168.1.100:18443") ?: "") }
            var saved by remember { mutableStateOf("") }
            MaterialTheme {
                Column(modifier = Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Vertex Phase 0 Widget Spike", style = MaterialTheme.typography.titleLarge)
                    OutlinedTextField(
                        value = ip,
                        onValueChange = { ip = it },
                        label = { Text("PC Spike IP:Port") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Button(onClick = {
                        prefs.edit().putString("pc_ip", ip.trim()).apply()
                        saved = "Saved $ip"
                    }) { Text("Save Target") }
                    if (saved.isNotEmpty()) Text(saved)
                    Text("Add the 4x2 'Vertex Widget Spike' to your home screen, then swipe this app away and tap Ping.")
                }
            }
        }
    }
}
