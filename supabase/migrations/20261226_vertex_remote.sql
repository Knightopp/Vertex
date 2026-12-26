-- Vertex Remote (Phase 3) — LOCAL DRAFT ONLY (do NOT apply to live project without approval).
--
-- Security note:
--   Both PC and phone sign in as the same Supabase user (auth.uid()).
--   Therefore, RLS below isolates YOUR account from other users and blocks
--   unauthenticated traffic, while ECDSA P-256 signatures remain the sole
--   cryptographic enforcement for send/receive direction and device identity.
--
-- No command queue table exists by design: power commands are NEVER queued for an offline PC.

-- Paired device registry (mirrors public keys approved on PC; revocation checked on PC too)
create table if not exists public.remote_devices (
  device_id text primary key,
  owner_id uuid not null references auth.users(id) on delete cascade,
  pc_id text not null,
  device_name text not null,
  pubkey_spki_b64 text not null,
  revoked_at timestamptz,
  created_at timestamptz not null default now()
);

alter table public.remote_devices enable row level security;

drop policy if exists "remote_devices_owner_all" on public.remote_devices;
create policy "remote_devices_owner_all"
  on public.remote_devices
  for all
  to authenticated
  using (auth.uid() = owner_id)
  with check (auth.uid() = owner_id);

-- Private Realtime Broadcast channel policy (topic format: remote:pc:<owner_uuid>:<pc_id>)
-- Blocks unauthenticated users and other accounts from joining or broadcasting.
drop policy if exists "remote_broadcast_owner_rw" on realtime.messages;
create policy "remote_broadcast_owner_rw"
  on realtime.messages
  for all
  to authenticated
  using (
    realtime.messages.extension = 'broadcast'
    and realtime.topic() like ('remote:pc:' || auth.uid()::text || ':%')
  )
  with check (
    realtime.messages.extension = 'broadcast'
    and realtime.topic() like ('remote:pc:' || auth.uid()::text || ':%')
  );
