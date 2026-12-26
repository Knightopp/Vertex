// Phase 0 throwaway spike: simulates the phone sending a single Broadcast `cmd`
// and measuring round-trip ack latency (or timing out if PC is offline).
//
// Usage (PowerShell):
//   $env:SUPABASE_URL="https://<ref>.supabase.co"
//   $env:SUPABASE_ANON_KEY="<anon-key>"
//   $env:SPIKE_TOPIC="vertex-spike-<random-suffix>"
//   node spike/supabase-spike/send_test.mjs

const url = process.env.SUPABASE_URL;
const anonKey = process.env.SUPABASE_ANON_KEY;
const topicSuffix = process.env.SPIKE_TOPIC;
const accessToken = process.env.SUPABASE_ACCESS_TOKEN || anonKey;
const isPrivate = process.env.SPIKE_PRIVATE === "true";

if (!url || !anonKey || !topicSuffix) {
  console.error("Missing env vars: SUPABASE_URL, SUPABASE_ANON_KEY, SPIKE_TOPIC");
  process.exit(1);
}

const wsUrl = `${url.replace(/^http/, "ws").replace(/\/+$/, "")}/realtime/v1/websocket?apikey=${encodeURIComponent(anonKey)}&vsn=1.0.0`;
const topic = `realtime:${topicSuffix}`;
const cmdId = `spike-${Date.now()}`;

const ws = new WebSocket(wsUrl);
let sentAt = 0;

const timer = setTimeout(() => {
  console.log("[timeout] No ack received in 5000ms (expected when PC is offline).");
  ws.close();
  process.exit(0);
}, 5000);

ws.addEventListener("open", () => {
  ws.send(JSON.stringify({
    topic,
    event: "phx_join",
    payload: {
      config: { broadcast: { ack: true, self: false }, private: isPrivate },
      access_token: accessToken,
    },
    ref: "1",
  }));
});

ws.addEventListener("message", (event) => {
  let msg;
  try {
    msg = JSON.parse(String(event.data));
  } catch {
    return;
  }

  if (msg.event === "phx_reply" && msg.ref === "1") {
    if (msg.payload?.status !== "ok") {
      console.error("[join failed]", msg.payload);
      clearTimeout(timer);
      ws.close();
      process.exit(1);
    }
    sentAt = Date.now();
    ws.send(JSON.stringify({
      topic,
      event: "broadcast",
      payload: {
        type: "broadcast",
        event: "cmd",
        payload: { cmd_id: cmdId, action: "ping", ts_ms: sentAt },
      },
      ref: "2",
    }));
    console.log(`[sent] cmd_id=${cmdId}`);
    return;
  }

  if (msg.event === "broadcast" && msg.payload?.event === "ack") {
    const data = msg.payload?.payload || {};
    if (data.cmd_id === cmdId) {
      const rtt = Date.now() - sentAt;
      console.log(`[ack] cmd_id=${cmdId} rtt_ms=${rtt} ok=${data.ok}`);
      clearTimeout(timer);
      ws.close();
      process.exit(0);
    }
  }
});
