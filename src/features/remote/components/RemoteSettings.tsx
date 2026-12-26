import { useEffect, useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { motion } from "framer-motion";
import { Shield, Smartphone, RefreshCw, Trash2, CheckCircle2, Copy, Monitor, AlertTriangle, Cloud } from "lucide-react";
import SectionHeading from "@/components/common/SectionHeading";
import { cn } from "@/lib/utils";
import { useLibraryStore } from "@/stores/library-store";
import { supabase, supabaseUrl, supabaseAnonKey } from "@/lib/supabase";

interface RemoteStatus {
  enabled: boolean;
  running: boolean;
  pcId: string;
  pcName: string;
  lanAddr: string | null;
  tlsCertSha256: string | null;
  pcSigningPubkeySpkiB64: string;
}

interface PairingPayload {
  protocol_version: number;
  pc_id: string;
  pc_name: string;
  lan_addr: string;
  tls_cert_sha256: string;
  pc_signing_pubkey_spki_b64: string;
  secret: string;
  expires_at_ms: number;
}

interface PairedDevice {
  device_id: string;
  device_name: string;
  paired_at_ms: number;
  last_seen_ms: number | null;
  revoked_at_ms: number | null;
}

interface AuditLogEntry {
  id: number;
  ts_ms: number;
  device_id: string | null;
  cmd_id: string | null;
  action: string;
  transport: string;
  ok: boolean;
  detail: string | null;
}

interface AllowlistedApp {
  app_id: string;
  title: string;
  executable_path: string;
  sha256: string | null;
  approved_at_ms: number;
}

interface LiveViewStatus {
  sunshineInstalled: boolean;
  sunshinePath: string | null;
  tailscaleInstalled: boolean;
  tailscalePath: string | null;
  securityNotice: string;
  guidance: string;
}

interface SupabaseRelayStatus {
  configured: boolean;
  running: boolean;
  connected: boolean;
  ownerUid: string | null;
  topic: string | null;
  lastError: string | null;
}

export default function RemoteSettings() {
  const [status, setStatus] = useState<RemoteStatus | null>(null);
  const [liveView, setLiveView] = useState<LiveViewStatus | null>(null);
  const [supaStatus, setSupaStatus] = useState<SupabaseRelayStatus | null>(null);
  const [pairing, setPairing] = useState<PairingPayload | null>(null);
  const [devices, setDevices] = useState<PairedDevice[]>([]);
  const [audit, setAudit] = useState<AuditLogEntry[]>([]);
  const [allowlist, setAllowlist] = useState<AllowlistedApp[]>([]);
  const [busy, setBusy] = useState(false);

  const libraryEntries = useLibraryStore((s) => s.entries);

  const refresh = useCallback(async () => {
    try {
      const [s, d, a, al, lv, sr] = await Promise.all([
        invoke<RemoteStatus>("remote_get_status"),
        invoke<PairedDevice[]>("remote_list_devices"),
        invoke<AuditLogEntry[]>("remote_list_audit", { limit: 30 }),
        invoke<AllowlistedApp[]>("remote_list_allowlist"),
        invoke<LiveViewStatus>("remote_get_live_view_status"),
        invoke<SupabaseRelayStatus>("remote_get_supabase_status"),
      ]);
      setStatus(s);
      setDevices(d);
      setAudit(a);
      setAllowlist(al);
      setLiveView(lv);
      setSupaStatus(sr);
    } catch (e: any) {
      toast.error(`Failed to load Remote status: ${e}`);
    }
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const toggleEnabled = async () => {
    if (!status || busy) return;
    setBusy(true);
    try {
      const next = await invoke<RemoteStatus>("remote_set_enabled", {
        enabled: !status.enabled,
      });
      setStatus(next);
      if (!next.enabled) setPairing(null);
      toast.success(next.enabled ? "Vertex Remote enabled (LAN TLS active)" : "Vertex Remote disabled");
    } catch (e: any) {
      toast.error(`Toggle failed: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  const generatePairing = async () => {
    try {
      const payload = await invoke<PairingPayload>("remote_create_pairing");
      setPairing(payload);
      toast.success("Single-use pairing payload generated (expires in 2 min)");
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const revokeDevice = async (deviceId: string) => {
    try {
      await invoke("remote_revoke_device", { deviceId });
      toast.success("Device revoked");
      refresh();
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const approveApp = async (entryId: string, title: string, executablePath: string) => {
    try {
      await invoke("remote_approve_app", {
        appId: entryId,
        title,
        executablePath,
      });
      toast.success(`Approved "${title}" for remote launch`);
      refresh();
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const removeApprovedApp = async (appId: string) => {
    try {
      await invoke("remote_remove_allowlist_app", { appId });
      toast.info("Removed from remote allowlist");
      refresh();
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const copyPairingJson = async () => {
    if (!pairing) return;
    await navigator.clipboard.writeText(JSON.stringify(pairing));
    toast.success("Pairing payload copied");
  };

  const connectSupabaseRelay = async () => {
    try {
      const { data, error } = await supabase.auth.getSession();
      if (error || !data.session) {
        toast.error("Sign in to your Vertex Supabase account first.");
        return;
      }
      const next = await invoke<SupabaseRelayStatus>("remote_configure_supabase", {
        url: supabaseUrl,
        anonKey: supabaseAnonKey,
        ownerUid: data.session.user.id,
        refreshToken: data.session.refresh_token,
        accessToken: data.session.access_token,
      });
      setSupaStatus(next);
      toast.success("Supabase relay configured (refresh token encrypted via DPAPI)");
    } catch (e: any) {
      toast.error(`Supabase relay error: ${e}`);
    }
  };

  const disconnectSupabaseRelay = async () => {
    try {
      const next = await invoke<SupabaseRelayStatus>("remote_clear_supabase");
      setSupaStatus(next);
      toast.info("Supabase relay disconnected and token cleared");
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const candidates = libraryEntries.filter(
    (e) => e.executablePath && !allowlist.some((a) => a.app_id === e.id)
  );

  return (
    <motion.div
      initial={{ opacity: 0, y: 10 }}
      animate={{ opacity: 1, y: 0 }}
      className="flex flex-col gap-8"
    >
      <section>
        <SectionHeading title="Vertex Remote (LAN Engine)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-4">
          <div className="flex items-center justify-between gap-4">
            <div>
              <h4 className="font-bold text-white text-lg flex items-center gap-2">
                <Shield className="w-5 h-5" /> Enable Remote Control
              </h4>
              <p className="text-white/50 text-sm mt-1">
                Disabled by default. Starts the pinned TLS WebSocket server on your local network with ECDSA P-256 mutual verification.
              </p>
            </div>
            <button
              onClick={toggleEnabled}
              disabled={!status || busy}
              className="relative inline-flex h-7 w-14 items-center rounded-full shrink-0 transition-colors cursor-pointer disabled:opacity-50"
            >
              <div
                className={cn(
                  "absolute inset-0 rounded-full transition-colors",
                  status?.enabled ? "bg-white" : "bg-white/10"
                )}
              />
              <span
                className={cn(
                  "absolute inline-block h-5 w-5 transform rounded-full transition-transform duration-200",
                  status?.enabled ? "translate-x-8 bg-black" : "translate-x-1 bg-white/50"
                )}
              />
            </button>
          </div>

          {status && (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-3 text-xs font-mono text-white/60 pt-3 border-t border-white/5">
              <div>LAN: <span className="text-white">{status.lanAddr ?? "stopped"}</span></div>
              <div>PC ID: <span className="text-white">{status.pcId.slice(0, 12)}…</span></div>
              <div className="md:col-span-2 truncate">
                TLS SHA-256: <span className="text-white">{status.tlsCertSha256 ?? "—"}</span>
              </div>
            </div>
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Pair a Device" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-4">
          <div className="flex items-center justify-between gap-4">
            <p className="text-white/50 text-sm">
              Generates a single-use pairing secret (valid 2 minutes) carrying LAN address, TLS cert fingerprint, and PC signing key.
            </p>
            <button
              onClick={generatePairing}
              disabled={!status?.running}
              className="flex items-center gap-2 px-5 py-2.5 rounded-xl bg-white text-black font-bold text-sm hover:bg-white/90 disabled:opacity-40 shrink-0"
            >
              <Smartphone className="w-4 h-4" /> New Pairing Payload
            </button>
          </div>
          {pairing && (
            <div className="p-4 rounded-xl bg-black/40 border border-white/10 flex flex-col gap-2">
              <div className="flex items-center justify-between">
                <span className="text-xs font-mono text-green-400">
                  Expires at {new Date(pairing.expires_at_ms).toLocaleTimeString()}
                </span>
                <button
                  onClick={copyPairingJson}
                  className="flex items-center gap-1 text-xs px-3 py-1 rounded-lg bg-white/10 hover:bg-white/20 text-white"
                >
                  <Copy className="w-3 h-3" /> Copy JSON
                </button>
              </div>
              <pre className="text-[11px] font-mono text-white/70 overflow-x-auto whitespace-pre-wrap break-all">
                {JSON.stringify(pairing, null, 2)}
              </pre>
            </div>
          )}
        </div>
      </section>

      <section>
        <div className="flex items-center justify-between">
          <SectionHeading title="Paired Devices" />
          <button onClick={refresh} className="text-xs flex items-center gap-1 text-white/50 hover:text-white">
            <RefreshCw className="w-3.5 h-3.5" /> Refresh
          </button>
        </div>
        <div className="mt-4 flex flex-col gap-2">
          {devices.length === 0 ? (
            <div className="p-6 text-center rounded-2xl border border-dashed border-white/10 text-white/40 text-sm">
              No devices paired yet.
            </div>
          ) : (
            devices.map((d) => (
              <div key={d.device_id} className="p-4 rounded-xl bg-black/30 border border-white/5 flex items-center justify-between">
                <div>
                  <div className="font-bold text-white flex items-center gap-2">
                    {d.device_name}
                    {d.revoked_at_ms && <span className="text-[10px] px-2 py-0.5 rounded bg-red-500/20 text-red-400">Revoked</span>}
                  </div>
                  <div className="text-xs text-white/40 font-mono">
                    {d.device_id} · paired {new Date(d.paired_at_ms).toLocaleString()}
                  </div>
                </div>
                {!d.revoked_at_ms && (
                  <button
                    onClick={() => revokeDevice(d.device_id)}
                    className="flex items-center gap-1.5 px-3 py-1.5 rounded-lg bg-red-500/10 hover:bg-red-500/20 text-red-400 text-xs font-bold"
                  >
                    <Trash2 className="w-3.5 h-3.5" /> Revoke
                  </button>
                )}
              </div>
            ))
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Approved Remote Apps (Rust-Owned Allowlist)" />
        <p className="text-white/50 text-sm mt-2 mb-4">
          Only apps explicitly approved here on the PC can be launched remotely by library ID. The phone can never send paths or arguments.
        </p>
        <div className="flex flex-col gap-2 mb-4">
          {allowlist.length === 0 ? (
            <div className="p-4 text-center rounded-xl border border-dashed border-white/10 text-white/40 text-sm">
              No apps approved for remote launch yet.
            </div>
          ) : (
            allowlist.map((app) => (
              <div key={app.app_id} className="p-3 rounded-xl bg-black/30 border border-white/5 flex items-center justify-between gap-4">
                <div className="min-w-0">
                  <div className="font-bold text-white text-sm flex items-center gap-1.5">
                    <CheckCircle2 className="w-4 h-4 text-green-400 shrink-0" /> {app.title}
                  </div>
                  <div className="text-[11px] text-white/40 font-mono truncate">{app.executable_path}</div>
                  {app.sha256 && (
                    <div className="text-[10px] text-green-400/70 font-mono truncate">
                      SHA-256 pinned: {app.sha256.slice(0, 16)}…
                    </div>
                  )}
                </div>
                <button
                  onClick={() => removeApprovedApp(app.app_id)}
                  className="text-xs px-3 py-1 rounded-lg bg-white/5 hover:bg-white/10 text-white/60 shrink-0"
                >
                  Remove
                </button>
              </div>
            ))
          )}
        </div>
        {candidates.length > 0 && (
          <div className="flex flex-wrap gap-2">
            {candidates.slice(0, 8).map((c) => (
              <button
                key={c.id}
                onClick={() => approveApp(c.id, c.title, c.executablePath!)}
                className="text-xs px-3 py-1.5 rounded-lg bg-white/10 hover:bg-white/20 text-white"
              >
                + Approve {c.title}
              </button>
            ))}
          </div>
        )}
      </section>

      <section>
        <SectionHeading title="Supabase Remote Relay (Away-from-Home)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-4">
            <div>
              <h4 className="font-bold text-white flex items-center gap-2">
                <Cloud className="w-4 h-4" /> Private Broadcast Channel
              </h4>
              <p className="text-white/50 text-xs mt-1">
                Runs inside Rust even when this window is closed to tray. Refresh token is stored DPAPI-encrypted; every command signature is verified locally on the PC.
              </p>
            </div>
            {supaStatus?.configured ? (
              <button
                onClick={disconnectSupabaseRelay}
                className="px-4 py-2 rounded-xl bg-red-500/10 hover:bg-red-500/20 text-red-400 text-xs font-bold shrink-0"
              >
                Disconnect
              </button>
            ) : (
              <button
                onClick={connectSupabaseRelay}
                className="px-4 py-2 rounded-xl bg-white text-black text-xs font-bold hover:bg-white/90 shrink-0"
              >
                Use Current Login
              </button>
            )}
          </div>
          {supaStatus && (
            <div className="text-xs font-mono text-white/60 flex flex-col gap-1 pt-2 border-t border-white/5">
              <div>
                State:{" "}
                <span className={supaStatus.connected ? "text-green-400" : supaStatus.configured ? "text-yellow-400" : "text-white/50"}>
                  {supaStatus.connected ? "Connected" : supaStatus.running ? "Connecting…" : supaStatus.configured ? "Configured (enable Remote)" : "Not configured"}
                </span>
              </div>
              {supaStatus.topic && <div className="truncate">Topic: <span className="text-white">{supaStatus.topic}</span></div>}
              {supaStatus.lastError && <div className="text-red-400">Error: {supaStatus.lastError}</div>}
            </div>
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Live View (Sunshine + Moonlight)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-3">
          {liveView ? (
            <>
              <div className="grid grid-cols-1 md:grid-cols-2 gap-3 text-xs font-mono">
                <div className="flex items-center gap-2">
                  <Monitor className="w-4 h-4 text-white/60" />
                  <span>Sunshine:</span>
                  <span className={liveView.sunshineInstalled ? "text-green-400" : "text-yellow-400"}>
                    {liveView.sunshineInstalled ? "Installed" : "Not detected"}
                  </span>
                </div>
                <div className="flex items-center gap-2">
                  <Shield className="w-4 h-4 text-white/60" />
                  <span>Tailscale:</span>
                  <span className={liveView.tailscaleInstalled ? "text-green-400" : "text-yellow-400"}>
                    {liveView.tailscaleInstalled ? "Installed" : "Not detected"}
                  </span>
                </div>
              </div>
              <p className="text-sm text-white/70">{liveView.guidance}</p>
              <div className="p-3 rounded-xl bg-amber-500/10 border border-amber-500/20 text-xs text-amber-200 flex items-start gap-2">
                <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
                <span>{liveView.securityNotice}</span>
              </div>
            </>
          ) : (
            <p className="text-sm text-white/40">Checking Sunshine & Tailscale status…</p>
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Command Audit Log" />
        <div className="mt-4 flex flex-col gap-1.5 max-h-64 overflow-y-auto">
          {audit.length === 0 ? (
            <div className="p-4 text-center rounded-xl border border-dashed border-white/10 text-white/40 text-sm">
              No remote commands logged yet.
            </div>
          ) : (
            audit.map((row) => (
              <div key={row.id} className="px-3 py-2 rounded-lg bg-black/30 border border-white/5 text-xs font-mono flex items-center justify-between gap-3">
                <div className="truncate">
                  <span className={row.ok ? "text-green-400" : "text-red-400"}>{row.ok ? "OK" : "DENY"}</span>
                  {" "}<span className="text-white">{row.action}</span>
                  {" "}<span className="text-white/40">({row.transport})</span>
                  {row.detail && <span className="text-white/50"> · {row.detail}</span>}
                </div>
                <span className="text-white/30 shrink-0">{new Date(row.ts_ms).toLocaleTimeString()}</span>
              </div>
            ))
          )}
        </div>
      </section>
    </motion.div>
  );
}
