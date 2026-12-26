// Phase 0 throwaway spike: Supabase Realtime Broadcast PC listener
// Uses Node 24's built-in WebSocket — zero npm installs, zero DB schema changes.
//
// Usage (PowerShell):
//   $env:SUPABASE_URL="https://<ref>.supabase.co"
//   $env:SUPABASE_ANON_KEY="<anon-key>"
//   $env:SPIKE_TOPIC="vertex-spike-<random-suffix>"
//   # Optional if testing private channel with an existing user JWT:
//   # $env:SUPABASE_ACCESS_TOKEN="<user-jwt>"
//   node spike/supabase-spike/pc_listener.mjs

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

let refCounter = 1;
const nextRef = () => String(refCounter++);

console.log(`=== Vertex Remote Phase 0 Supabase Broadcast Spike (PC) ===`);
console.log(`Topic:   ${topic} (private=${isPrivate})`);
console.log(`Note:    Ephemeral Broadcast only. No Postgres tables or RLS modified.`);
console.log(`-----------------------------------------------------------`);

const ws = new WebSocket(wsUrl);
let heartbeat = null;

ws.addEventListener("open", () => {
  console.log("[open] Connected to Supabase Realtime. Joining channel...");
  ws.send(JSON.stringify({
    topic,
    event: "phx_join",
    payload: {
      config: {
        broadcast: { ack: true, self: false },
        presence: { key: "" },
        private: isPrivate,
      },
      access_token: accessToken,
    },
    ref: nextRef(),
  }));

  heartbeat = setInterval(() => {
    if (ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({
        topic: "phoenix",
        event: "heartbeat",
        payload: {},
        ref: nextRef(),
      }));
    }
  }, 25000);
});

ws.addEventListener("message", (event) => {
  let msg;
  try {
    msg = JSON.parse(String(event.data));
  } catch {
    return;
  }

  if (msg.event === "phx_reply" && msg.topic === topic) {
    console.log(`[join] status=${msg.payload?.status}`, msg.payload?.response || "");
    return;
  }

  if (msg.event === "broadcast" && msg.payload?.event === "cmd") {
    const now = Date.now();
    const data = msg.payload?.payload || {};
    const oneWayMs = typeof data.ts_ms === "number" ? now - data.ts_ms : "n/a";
    console.log(`[cmd] id=${data.cmd_id ?? "?"} action=${data.action ?? "?"} one_way_ms=${oneWayMs}`);

    ws.send(JSON.stringify({
      topic,
      event: "broadcast",
      payload: {
        type: "broadcast",
        event: "ack",
        payload: {
          cmd_id: data.cmd_id ?? null,
          ok: true,
          phone_ts_ms: data.ts_ms ?? null,
          pc_ts_ms: now,
        },
      },
      ref: nextRef(),
    }));
  }
});

ws.addEventListener("close", (e) => {
  if (heartbeat) clearInterval(heartbeat);
  console.log(`[close] code=${e.code} reason=${e.reason || ""}`);
});

ws.addEventListener("error", (err) => {
  console.error("[error]", err?.message || err);
});
