import { useEffect, useState, useCallback } from "react";
import { invoke } from "@tauri-apps/api/core";
import { toast } from "sonner";
import { motion } from "framer-motion";
import {
  Shield,
  Smartphone,
  RefreshCw,
  Trash2,
  CheckCircle2,
  Copy,
  Monitor,
  AlertTriangle,
  Cloud,
  KeyRound,
  Check,
  X,
} from "lucide-react";
import SectionHeading from "@/components/common/SectionHeading";
import { cn } from "@/lib/utils";
import { useLibraryStore } from "@/stores/library-store";
import { supabase, supabaseUrl, supabaseAnonKey } from "@/lib/supabase";

interface RemoteStatus {
  enabled: boolean;
  running: boolean;
  pcId: string;
  pcCode: string;
  pcName: string;
  lanAddr: string | null;
  tlsCertSha256: string | null;
  pcSigningPubkeySpkiB64: string;
}

interface PinSession {
  pcCode: string;
  pin: string;
  expiresAtMs: number;
  attemptsLeft: number;
}

interface PendingPairing {
  deviceId: string;
  deviceName: string;
  devicePubkeySpkiB64: string;
  sasCode: string;
  transport: string;
  requestedAtMs: number;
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
  const [pinSession, setPinSession] = useState<PinSession | null>(null);
  const [pending, setPending] = useState<PendingPairing[]>([]);
  const [liveView, setLiveView] = useState<LiveViewStatus | null>(null);
  const [supaStatus, setSupaStatus] = useState<SupabaseRelayStatus | null>(null);
  const [devices, setDevices] = useState<PairedDevice[]>([]);
  const [audit, setAudit] = useState<AuditLogEntry[]>([]);
  const [allowlist, setAllowlist] = useState<AllowlistedApp[]>([]);
  const [busy, setBusy] = useState(false);

  const libraryEntries = useLibraryStore((s) => s.entries);

  const refresh = useCallback(async () => {
    try {
      const [s, d, a, al, lv, sr, ps, pp] = await Promise.all([
        invoke<RemoteStatus>("remote_get_status"),
        invoke<PairedDevice[]>("remote_list_devices"),
        invoke<AuditLogEntry[]>("remote_list_audit", { limit: 30 }),
        invoke<AllowlistedApp[]>("remote_list_allowlist"),
        invoke<LiveViewStatus>("remote_get_live_view_status"),
        invoke<SupabaseRelayStatus>("remote_get_supabase_status"),
        invoke<PinSession | null>("remote_get_pin_pairing"),
        invoke<PendingPairing[]>("remote_list_pending_pairings"),
      ]);
      setStatus(s);
      setDevices(d);
      setAudit(a);
      setAllowlist(al);
      setLiveView(lv);
      setSupaStatus(sr);
      setPinSession(ps);
      setPending(pp);
    } catch (e: any) {
      toast.error(`Failed to load Remote status: ${e}`);
    }
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // Poll Supabase relay status briefly while connecting so the badge flips from "Connecting…" to "Connected"
  useEffect(() => {
    if (!supaStatus?.running || supaStatus.connected) return;
    const t = setInterval(() => {
      invoke<SupabaseRelayStatus>("remote_get_supabase_status")
        .then(setSupaStatus)
        .catch(() => {});
    }, 1500);
    return () => clearInterval(t);
  }, [supaStatus?.running, supaStatus?.connected]);

  // Poll pending approvals only while a 6-digit PIN session is actively open
  useEffect(() => {
    if (!pinSession) return;
    const t = setInterval(() => {
      invoke<PendingPairing[]>("remote_list_pending_pairings")
        .then(setPending)
        .catch(() => {});
    }, 2000);
    return () => clearInterval(t);
  }, [pinSession]);

  const publishPcToSupabase = useCallback(async (s: RemoteStatus, ownerUid: string) => {
    const { error } = await supabase.from("remote_pcs").upsert({
      pc_code: s.pcCode,
      owner_id: ownerUid,
      pc_id: s.pcId,
      pc_name: s.pcName,
      pc_pubkey_spki_b64: s.pcSigningPubkeySpkiB64,
      lan_addr: s.lanAddr,
      tls_cert_sha256: s.tlsCertSha256,
      updated_at: new Date().toISOString(),
    });
    if (error) {
      toast.error(`Failed to publish PC code: ${error.message}`);
      return false;
    }
    return true;
  }, []);

  // Auto-publish PC Device Code to Supabase whenever Remote is enabled and Supabase Relay is configured
  useEffect(() => {
    if (!status?.enabled || !supaStatus?.configured || !supaStatus.ownerUid) return;
    publishPcToSupabase(status, supaStatus.ownerUid);
  }, [
    status?.enabled,
    status?.lanAddr,
    status?.tlsCertSha256,
    status?.pcCode,
    supaStatus?.configured,
    supaStatus?.ownerUid,
    publishPcToSupabase,
  ]);

  const toggleEnabled = async () => {
    if (!status || busy) return;
    setBusy(true);
    try {
      const next = await invoke<RemoteStatus>("remote_set_enabled", {
        enabled: !status.enabled,
      });
      setStatus(next);
      if (!next.enabled) {
        setPinSession(null);
        setPending([]);
      }
      toast.success(next.enabled ? "Vertex Remote enabled" : "Vertex Remote disabled");
      refresh();
    } catch (e: any) {
      toast.error(`Toggle failed: ${e}`);
    } finally {
      setBusy(false);
    }
  };

  const generatePin = async () => {
    try {
      const sess = await invoke<PinSession>("remote_create_pin_pairing");
      setPinSession(sess);
      setPending([]);
      toast.success("6-digit Pairing PIN generated (expires in 5 min)");
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const approvePending = async (deviceId: string) => {
    try {
      await invoke("remote_approve_pending_pairing", { deviceId });
      toast.success("Device approved & permanently paired!");
      refresh();
    } catch (e: any) {
      toast.error(String(e));
    }
  };

  const rejectPending = async (deviceId: string) => {
    try {
      await invoke("remote_reject_pending_pairing", { deviceId });
      toast.info("Pairing request rejected");
      refresh();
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
      toast.success(`Approved "${title}" for remote launch (SHA-256 pinned)`);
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
      const freshStatus = await invoke<RemoteStatus>("remote_get_status");
      setStatus(freshStatus);
      const published = await publishPcToSupabase(freshStatus, data.session.user.id);
      if (published) {
        toast.success(`Published ${freshStatus.pcCode} & Supabase relay connected!`);
      }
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

  const copyCode = async (value: string, label: string) => {
    await navigator.clipboard.writeText(value);
    toast.success(`${label} copied`);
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
        <SectionHeading title="Vertex Remote (This PC)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-5">
          <div className="flex items-center justify-between gap-4">
            <div>
              <h4 className="font-bold text-white text-lg flex items-center gap-2">
                <Shield className="w-5 h-5" /> Enable Remote Control
              </h4>
              <p className="text-white/50 text-sm mt-1">
                Disabled by default. Connects inside the actual Vertex app using your unique Device Code and ECDSA P-256 signatures.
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
            <div className="p-4 rounded-xl bg-black/40 border border-white/10 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
              <div>
                <div className="text-[11px] uppercase tracking-wider text-white/40 font-semibold">
                  Your PC Device Code
                </div>
                <div className="text-2xl font-mono font-black tracking-widest text-white mt-0.5">
                  {status.pcCode}
                </div>
              </div>
              <button
                onClick={() => copyCode(status.pcCode, "Device Code")}
                className="flex items-center gap-1.5 px-4 py-2 rounded-xl bg-white/10 hover:bg-white/20 text-white text-xs font-bold shrink-0"
              >
                <Copy className="w-3.5 h-3.5" /> Copy Code
              </button>
            </div>
          )}

          {status && (
            <div className="grid grid-cols-1 md:grid-cols-2 gap-2 text-xs font-mono text-white/50">
              <div>LAN: <span className="text-white">{status.lanAddr ?? "stopped"}</span></div>
              <div>TLS SHA-256: <span className="text-white">{status.tlsCertSha256 ? `${status.tlsCertSha256.slice(0, 16)}…` : "—"}</span></div>
            </div>
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Pair Your Phone (Short Code + PIN)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-4">
          <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
            <p className="text-white/50 text-sm">
              In the <b>Vertex</b> mobile app, open <b>Remote</b> and type your Device Code above plus this one-time 6-digit PIN (valid 5 minutes, max 5 tries).
            </p>
            <button
              onClick={generatePin}
              disabled={!status?.running}
              className="flex items-center gap-2 px-5 py-2.5 rounded-xl bg-white text-black font-bold text-sm hover:bg-white/90 disabled:opacity-40 shrink-0"
            >
              <KeyRound className="w-4 h-4" /> New 6-Digit PIN
            </button>
          </div>

          {pinSession && (
            <div className="p-5 rounded-xl bg-black/40 border border-white/10 flex flex-col sm:flex-row sm:items-center justify-between gap-3">
              <div>
                <div className="text-[11px] uppercase tracking-wider text-green-400 font-semibold">
                  Active One-Time Pairing PIN
                </div>
                <div className="text-3xl font-mono font-black tracking-[0.35em] text-white mt-1">
                  {pinSession.pin}
                </div>
              </div>
              <div className="text-xs font-mono text-white/50 sm:text-right">
                <div>Expires {new Date(pinSession.expiresAtMs).toLocaleTimeString()}</div>
                <div>{pinSession.attemptsLeft} attempts left</div>
              </div>
            </div>
          )}

          {pending.length > 0 && (
            <div className="flex flex-col gap-2 pt-2 border-t border-white/5">
              <div className="text-xs font-bold text-amber-300">
                Pending Device Approval — verify the 6-digit match code on your phone:
              </div>
              {pending.map((p) => (
                <div
                  key={p.deviceId}
                  className="p-4 rounded-xl bg-amber-500/10 border border-amber-500/30 flex flex-col sm:flex-row sm:items-center justify-between gap-3"
                >
                  <div>
                    <div className="font-bold text-white flex items-center gap-2">
                      <Smartphone className="w-4 h-4" /> {p.deviceName}
                    </div>
                    <div className="text-xs font-mono text-amber-200 mt-1">
                      Match Code: <span className="text-lg font-black tracking-widest">{p.sasCode}</span>
                    </div>
                  </div>
                  <div className="flex gap-2">
                    <button
                      onClick={() => approvePending(p.deviceId)}
                      className="flex items-center gap-1 px-4 py-2 rounded-xl bg-green-500 text-black text-xs font-bold hover:bg-green-400"
                    >
                      <Check className="w-3.5 h-3.5" /> Approve
                    </button>
                    <button
                      onClick={() => rejectPending(p.deviceId)}
                      className="flex items-center gap-1 px-3 py-2 rounded-xl bg-white/10 text-white text-xs font-bold hover:bg-white/20"
                    >
                      <X className="w-3.5 h-3.5" /> Reject
                    </button>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>
      </section>

      <section>
        <SectionHeading title="Supabase Remote Relay (Find PC by Code)" />
        <div className="mt-4 p-6 rounded-2xl bg-black/20 border border-white/5 flex flex-col gap-3">
          <div className="flex items-center justify-between gap-4">
            <div>
              <h4 className="font-bold text-white flex items-center gap-2">
                <Cloud className="w-4 h-4" /> Publish Device Code & Relay
              </h4>
              <p className="text-white/50 text-xs mt-1">
                Registers <b>{status?.pcCode ?? "your PC code"}</b> under your Vertex account so your phone connects without an IP. Refresh token is DPAPI-encrypted; runs even when closed to tray.
              </p>
            </div>
            {supaStatus?.configured ? (
              <div className="flex items-center gap-2 shrink-0">
                <button
                  onClick={async () => {
                    if (!status) return;
                    const { data } = await supabase.auth.getSession();
                    const uid = data.session?.user?.id || supaStatus.ownerUid;
                    if (!uid) {
                      toast.error("Sign in to your Vertex Supabase account first.");
                      return;
                    }
                    const ok = await publishPcToSupabase(status, uid);
                    if (ok) toast.success(`Published ${status.pcCode} to cloud!`);
                  }}
                  className="px-3 py-2 rounded-xl bg-white/10 hover:bg-white/20 text-white text-xs font-bold"
                >
                  Re-publish Code
                </button>
                <button
                  onClick={disconnectSupabaseRelay}
                  className="px-4 py-2 rounded-xl bg-red-500/10 hover:bg-red-500/20 text-red-400 text-xs font-bold"
                >
                  Disconnect
                </button>
              </div>
            ) : (
              <button
                onClick={connectSupabaseRelay}
                className="px-4 py-2 rounded-xl bg-white text-black text-xs font-bold hover:bg-white/90 shrink-0"
              >
                Connect Account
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
              {supaStatus.lastError && <div className="text-red-400">Error: {supaStatus.lastError}</div>}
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
