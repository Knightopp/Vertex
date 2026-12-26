import { useEffect, useState, useRef } from "react";
import Layout from "@/components/layout/Layout";
import SectionHeading from "@/components/common/SectionHeading";
import { supabase } from "@/lib/supabase";
import { useAuthStore } from "@/stores/auth-store";
import {
  getOrCreateDeviceIdentity,
  signCommandEnvelope,
  verifyPcAck,
} from "@/lib/remote-crypto";
import { toast } from "sonner";
import {
  Smartphone,
  Lock,
  Moon,
  RotateCcw,
  Power,
  Volume2,
  VolumeX,
  Play,
  SkipBack,
  SkipForward,
  Monitor,
  Activity,
  Unlink,
  RefreshCw,
} from "lucide-react";

interface PairedPc {
  pc_code: string;
  pc_id: string;
  pc_name: string;
  pc_pubkey_spki_b64: string;
  lan_addr: string | null;
  tls_cert_sha256: string | null;
  owner_id: string;
}

interface StatsData {
  cpu_percent: number;
  ram_used_mb: number;
  ram_total_mb: number;
  disk_used_gb: number;
  disk_total_gb: number;
  battery_percent: number | null;
  battery_charging: boolean | null;
  uptime_secs: number;
}

const PAIRED_PC_KEY = "vertex_remote_paired_pc_v1";

export default function Remote() {
  const { user } = useAuthStore();
  const [pairedPc, setPairedPc] = useState<PairedPc | null>(() => {
    try {
      const raw = localStorage.getItem(PAIRED_PC_KEY);
      return raw ? JSON.parse(raw) : null;
    } catch {
      return null;
    }
  });
  const [pcCodeInput, setPcCodeInput] = useState("");
  const [pinInput, setPinInput] = useState("");
  const [sasCode, setSasCode] = useState<string | null>(null);
  const [pairingBusy, setPairingBusy] = useState(false);

  const [status, setStatus] = useState("Ready");
  const [lastUpdated, setLastUpdated] = useState<number | null>(null);
  const [stats, setStats] = useState<StatsData | null>(null);
  const [volume, setVolume] = useState(50);
  const [log, setLog] = useState<string[]>([]);
  const [confirmAction, setConfirmAction] = useState<"sleep" | "restart" | "shutdown" | null>(null);
  const [busy, setBusy] = useState(false);

  const pendingAckRef = useRef<Map<string, (ack: any) => void>>(new Map());
  const channelRef = useRef<ReturnType<typeof supabase.channel> | null>(null);

  const addLog = (msg: string) =>
    setLog((prev) => [`${new Date().toLocaleTimeString()} · ${msg}`, ...prev].slice(0, 25));

  useEffect(() => {
    if (!pairedPc || !user) return;
    let cancelled = false;
    let ch: ReturnType<typeof supabase.channel> | null = null;

    (async () => {
      const { data } = await supabase.auth.getSession();
      if (data.session?.access_token) {
        await supabase.realtime.setAuth(data.session.access_token);
      }
      if (cancelled) return;

      const topic = `remote:pc:${pairedPc.owner_id}:${pairedPc.pc_id}`;
      ch = supabase.channel(topic, {
        config: { broadcast: { self: false, ack: true }, private: true },
      });

      ch.on("broadcast", { event: "ack" }, (msg: any) => {
        const ack = msg?.payload;
        if (ack?.cmd_id && pendingAckRef.current.has(ack.cmd_id)) {
          const resolver = pendingAckRef.current.get(ack.cmd_id)!;
          pendingAckRef.current.delete(ack.cmd_id);
          resolver(ack);
        }
      });

      ch.subscribe((s, err) => {
        if (s === "SUBSCRIBED") setStatus("Connected (Supabase)");
        else if (s === "CHANNEL_ERROR" || s === "TIMED_OUT") {
          setStatus(`Disconnected${err?.message ? `: ${err.message}` : ""}`);
        }
      });

      channelRef.current = ch;
    })();

    return () => {
      cancelled = true;
      if (ch) supabase.removeChannel(ch);
      channelRef.current = null;
    };
  }, [pairedPc?.pc_id, pairedPc?.owner_id, user?.id]);

  const handlePairByCode = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!user) {
      toast.error("Sign in to your Vertex account first.");
      return;
    }
    const cleanCode = pcCodeInput.trim().toUpperCase();
    const cleanPin = pinInput.trim();
    if (!/^VTX-[A-Z0-9]{4}-[A-Z0-9]{4}$/.test(cleanCode)) {
      toast.error("Enter a valid Device Code (e.g. VTX-7K9P-3M2Q).");
      return;
    }
    if (!/^\d{6}$/.test(cleanPin)) {
      toast.error("Enter the 6-digit pairing PIN shown on your PC.");
      return;
    }

    setPairingBusy(true);
    setSasCode(null);
    try {
      const { data: pc, error } = await supabase
        .from("remote_pcs")
        .select("*")
        .eq("pc_code", cleanCode)
        .maybeSingle();

      if (error) {
        toast.error(`Lookup failed: ${error.message}`);
        setPairingBusy(false);
        return;
      }
      if (!pc) {
        toast.error(
          `Code ${cleanCode} not found under your signed-in account. Click "Connect Account" or "Re-publish Code" on your PC (make sure both devices use the exact same Vertex account).`
        );
        setPairingBusy(false);
        return;
      }

      const { data: sessData } = await supabase.auth.getSession();
      if (sessData.session?.access_token) {
        await supabase.realtime.setAuth(sessData.session.access_token);
      }

      const identity = await getOrCreateDeviceIdentity();
      const topic = `remote:pc:${pc.owner_id}:${pc.pc_id}`;
      const ch = supabase.channel(topic, {
        config: { broadcast: { self: false, ack: true }, private: true },
      });

      const pairDone = await new Promise<{ status: string; sas_code?: string; error?: string }>((resolve) => {
        const timer = setTimeout(() => resolve({ status: "timeout", error: "PC did not respond (is Remote + PIN active on PC?)" }), 8000);
        ch.on("broadcast", { event: "pair_status" }, (msg: any) => {
          const p = msg?.payload;
          if (p?.device_id === identity.deviceId) {
            clearTimeout(timer);
            resolve(p);
          }
        });
        ch.subscribe(async (s, err) => {
          if (s === "SUBSCRIBED") {
            await ch.send({
              type: "broadcast",
              event: "pair_pin",
              payload: {
                pin: cleanPin,
                device_id: identity.deviceId,
                device_name: "Vertex Mobile",
                device_pubkey_spki_b64: identity.pubkeySpkiB64,
                tls_cert_sha256: pc.tls_cert_sha256 ?? "",
              },
            });
          } else if (s === "CHANNEL_ERROR" || s === "TIMED_OUT") {
            clearTimeout(timer);
            resolve({ status: "error", error: `Channel ${s}${err?.message ? `: ${err.message}` : ""}` });
          }
        });
      });

      supabase.removeChannel(ch);

      if (pairDone.status === "pending_approval" && pairDone.sas_code) {
        setSasCode(pairDone.sas_code);
        localStorage.setItem(PAIRED_PC_KEY, JSON.stringify(pc));
        setPairedPc(pc as PairedPc);
        toast.success(`Match code ${pairDone.sas_code} — click Approve on your PC to finish pairing!`);
      } else {
        toast.error(pairDone.error || "Pairing rejected.");
      }
    } catch (err: any) {
      toast.error(String(err));
    } finally {
      setPairingBusy(false);
    }
  };

  const sendCommand = async (action: string, payloadObj: Record<string, any> = {}) => {
    if (!pairedPc || !channelRef.current) {
      toast.error("Not connected to your PC.");
      return;
    }
    setBusy(true);
    try {
      const identity = await getOrCreateDeviceIdentity();
      const env = await signCommandEnvelope(identity, action, JSON.stringify(payloadObj));

      const ack = await new Promise<any | null>((resolve) => {
        const timer = setTimeout(() => {
          pendingAckRef.current.delete(env.cmd_id);
          resolve(null);
        }, 6000);
        pendingAckRef.current.set(env.cmd_id, (a) => {
          clearTimeout(timer);
          resolve(a);
        });
        channelRef.current!.send({
          type: "broadcast",
          event: "cmd",
          payload: env,
        });
      });

      if (!ack) {
        setStatus("PC Offline / Timeout");
        addLog(`ERR ${action}: offline_or_timeout`);
        toast.error("PC did not respond (offline or not yet approved).");
        return;
      }

      const verified = await verifyPcAck(pairedPc.pc_pubkey_spki_b64, ack);
      if (!verified) {
        addLog(`ERR ${action}: bad_pc_signature`);
        toast.error("PC signature check failed — response ignored!");
        return;
      }

      setLastUpdated(Date.now());
      if (ack.ok) {
        setStatus("Online (Verified)");
        if (action === "get_stats" && ack.data_json) {
          setStats(JSON.parse(ack.data_json));
        }
        addLog(`OK ${action}`);
        toast.success(`${action} done`);
      } else {
        addLog(`DENY ${action}: ${ack.error_code}`);
        toast.error(`${ack.error_code}: ${ack.error_message || "rejected"}`);
      }
    } finally {
      setBusy(false);
    }
  };

  const unpair = () => {
    localStorage.removeItem(PAIRED_PC_KEY);
    setPairedPc(null);
    setStats(null);
    setSasCode(null);
    setStatus("Not paired");
  };

  return (
    <Layout>
      <div className="max-w-3xl mx-auto px-4 py-8 pb-24 flex flex-col gap-6">
        <div className="flex items-center justify-between">
          <div>
            <h1 className="text-3xl font-black text-white flex items-center gap-2.5">
              <Smartphone className="w-7 h-7" /> Remote
            </h1>
            <p className="text-white/50 text-sm mt-1">
              Control your PC securely using its unique Vertex Device Code.
            </p>
          </div>
          {pairedPc && (
            <button
              onClick={unpair}
              className="flex items-center gap-1.5 text-xs px-3 py-2 rounded-xl bg-white/5 hover:bg-white/10 text-white/60"
            >
              <Unlink className="w-3.5 h-3.5" /> Unpair
            </button>
          )}
        </div>

        {!pairedPc ? (
          <form
            onSubmit={handlePairByCode}
            className="p-6 rounded-3xl bg-[#111111] border border-white/5 flex flex-col gap-4"
          >
            <SectionHeading title="Connect to a PC" />
            <p className="text-sm text-white/60">
              On your PC, open <b>Settings → Remote</b>, turn on Remote + Supabase Relay, and enter its Device Code and 6-digit Pairing PIN below. No JSON or IP address needed.
            </p>
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <input
                type="text"
                value={pcCodeInput}
                onChange={(e) => setPcCodeInput(e.target.value.toUpperCase())}
                placeholder="VTX-7K9P-3M2Q"
                className="px-4 py-3 rounded-xl bg-black/40 border border-white/10 text-white font-mono tracking-wider placeholder:text-white/30"
              />
              <input
                type="text"
                inputMode="numeric"
                maxLength={6}
                value={pinInput}
                onChange={(e) => setPinInput(e.target.value.replace(/\D/g, ""))}
                placeholder="6-digit PIN"
                className="px-4 py-3 rounded-xl bg-black/40 border border-white/10 text-white font-mono tracking-widest placeholder:text-white/30"
              />
            </div>
            <button
              type="submit"
              disabled={pairingBusy}
              className="px-6 py-3 rounded-xl bg-white text-black font-bold hover:bg-white/90 disabled:opacity-50"
            >
              {pairingBusy ? "Connecting…" : "Pair PC"}
            </button>
          </form>
        ) : (
          <>
            {sasCode && (
              <div className="p-4 rounded-2xl bg-amber-500/10 border border-amber-500/30 text-amber-200 text-sm">
                Waiting for approval on <b>{pairedPc.pc_name}</b>. Confirm this 6-digit match code matches your PC:{" "}
                <span className="font-mono font-black text-lg tracking-widest ml-1">{sasCode}</span>
              </div>
            )}

            <div className="p-5 rounded-3xl bg-[#111111] border border-white/5 flex flex-col gap-3">
              <div className="flex items-center justify-between">
                <div>
                  <div className="text-lg font-bold text-white">{pairedPc.pc_name}</div>
                  <div className="text-xs font-mono text-white/40">
                    {pairedPc.pc_code} · {status}
                    {lastUpdated ? ` · updated ${new Date(lastUpdated).toLocaleTimeString()}` : ""}
                  </div>
                </div>
                <button
                  onClick={() => sendCommand("get_stats")}
                  disabled={busy}
                  className="p-2.5 rounded-xl bg-white/10 hover:bg-white/20 text-white disabled:opacity-50"
                  title="Refresh Stats"
                >
                  <RefreshCw className="w-4 h-4" />
                </button>
              </div>

              {stats && (
                <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 pt-2 border-t border-white/5 text-xs font-mono">
                  <div className="p-3 rounded-xl bg-black/30">
                    <div className="text-white/40">CPU</div>
                    <div className="text-white font-bold text-base">{Math.round(stats.cpu_percent)}%</div>
                  </div>
                  <div className="p-3 rounded-xl bg-black/30">
                    <div className="text-white/40">RAM</div>
                    <div className="text-white font-bold text-base">
                      {Math.round(stats.ram_used_mb / 1024)}/{Math.round(stats.ram_total_mb / 1024)} GB
                    </div>
                  </div>
                  <div className="p-3 rounded-xl bg-black/30">
                    <div className="text-white/40">Disk</div>
                    <div className="text-white font-bold text-base">
                      {stats.disk_used_gb}/{stats.disk_total_gb} GB
                    </div>
                  </div>
                  <div className="p-3 rounded-xl bg-black/30">
                    <div className="text-white/40">Battery</div>
                    <div className="text-white font-bold text-base">
                      {stats.battery_percent !== null ? `${stats.battery_percent}%` : "AC"}
                    </div>
                  </div>
                </div>
              )}
            </div>

            <div className="grid grid-cols-2 sm:grid-cols-4 gap-3">
              <button onClick={() => sendCommand("lock")} disabled={busy} className="p-4 rounded-2xl bg-[#111111] border border-white/5 hover:bg-white/5 flex flex-col items-center gap-2 text-white font-semibold text-sm">
                <Lock className="w-5 h-5" /> Lock
              </button>
              <button onClick={() => setConfirmAction("sleep")} disabled={busy} className="p-4 rounded-2xl bg-[#111111] border border-white/5 hover:bg-white/5 flex flex-col items-center gap-2 text-white font-semibold text-sm">
                <Moon className="w-5 h-5" /> Sleep
              </button>
              <button onClick={() => setConfirmAction("restart")} disabled={busy} className="p-4 rounded-2xl bg-[#111111] border border-white/5 hover:bg-white/5 flex flex-col items-center gap-2 text-white font-semibold text-sm">
                <RotateCcw className="w-5 h-5" /> Restart
              </button>
              <button onClick={() => setConfirmAction("shutdown")} disabled={busy} className="p-4 rounded-2xl bg-[#111111] border border-white/5 hover:bg-red-500/10 flex flex-col items-center gap-2 text-red-400 font-semibold text-sm">
                <Power className="w-5 h-5" /> Shutdown
              </button>
            </div>

            <div className="p-5 rounded-3xl bg-[#111111] border border-white/5 flex flex-col gap-4">
              <div className="flex items-center gap-3">
                <Volume2 className="w-5 h-5 text-white/60 shrink-0" />
                <input
                  type="range"
                  min={0}
                  max={100}
                  value={volume}
                  onChange={(e) => setVolume(Number(e.target.value))}
                  onMouseUp={() => sendCommand("set_volume", { level: volume })}
                  onTouchEnd={() => sendCommand("set_volume", { level: volume })}
                  className="flex-1"
                />
                <span className="text-xs font-mono text-white w-9 text-right">{volume}%</span>
                <button
                  onClick={() => sendCommand("toggle_mute")}
                  className="p-2 rounded-xl bg-white/10 hover:bg-white/20 text-white"
                >
                  <VolumeX className="w-4 h-4" />
                </button>
              </div>
              <div className="flex items-center justify-center gap-3">
                <button onClick={() => sendCommand("media_key", { key: "prev" })} className="p-3 rounded-xl bg-white/5 hover:bg-white/15 text-white">
                  <SkipBack className="w-4 h-4" />
                </button>
                <button onClick={() => sendCommand("media_key", { key: "play_pause" })} className="px-6 py-3 rounded-xl bg-white text-black font-bold flex items-center gap-2">
                  <Play className="w-4 h-4" /> Play / Pause
                </button>
                <button onClick={() => sendCommand("media_key", { key: "next" })} className="p-3 rounded-xl bg-white/5 hover:bg-white/15 text-white">
                  <SkipForward className="w-4 h-4" />
                </button>
              </div>
            </div>

            <a
              href="https://moonlight-stream.org/"
              target="_blank"
              rel="noreferrer"
              className="p-4 rounded-2xl bg-[#111111] border border-white/5 hover:bg-white/5 flex items-center justify-between text-white"
            >
              <div className="flex items-center gap-3">
                <Monitor className="w-5 h-5" />
                <div>
                  <div className="font-bold text-sm">Live View (Moonlight)</div>
                  <div className="text-xs text-white/40">Remote input counts as full control of your PC.</div>
                </div>
              </div>
              <Activity className="w-4 h-4 text-white/40" />
            </a>

            <div className="p-4 rounded-2xl bg-[#111111] border border-white/5">
              <div className="text-xs font-bold text-white/60 mb-2">Command Log</div>
              {log.length === 0 ? (
                <div className="text-xs text-white/30">No commands sent yet.</div>
              ) : (
                <div className="flex flex-col gap-1 font-mono text-[11px] text-white/70 max-h-40 overflow-y-auto">
                  {log.map((l, i) => (
                    <div key={i}>{l}</div>
                  ))}
                </div>
              )}
            </div>
          </>
        )}

        {confirmAction && (
          <div className="fixed inset-0 z-50 bg-black/70 flex items-center justify-center p-4">
            <div className="bg-[#181818] border border-white/10 rounded-3xl p-6 max-w-sm w-full flex flex-col gap-4">
              <h3 className="text-xl font-black text-white capitalize">Confirm {confirmAction}?</h3>
              <p className="text-sm text-white/60">
                Executes cleanly on your PC without force-closing apps.
              </p>
              <div className="flex gap-2 justify-end">
                <button
                  onClick={() => setConfirmAction(null)}
                  className="px-4 py-2 rounded-xl bg-white/5 text-white text-sm font-semibold"
                >
                  Cancel
                </button>
                <button
                  onClick={() => {
                    const a = confirmAction;
                    setConfirmAction(null);
                    sendCommand(a);
                  }}
                  className="px-4 py-2 rounded-xl bg-white text-black text-sm font-bold"
                >
                  Confirm
                </button>
              </div>
            </div>
          </div>
        )}
      </div>
    </Layout>
  );
}
