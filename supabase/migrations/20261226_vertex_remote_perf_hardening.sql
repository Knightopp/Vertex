-- Vertex Remote (Phase 5) — LOCAL DRAFT ONLY (do NOT apply to live project without approval).
-- Fixes Supabase performance advisor lints on `public.remote_devices` and `realtime.messages`:
--   1. Adds covering index for foreign key `remote_devices_owner_id_fkey`.
--   2. Wraps `auth.uid()` in `(select auth.uid())` so Postgres evaluates it once per statement.

create index if not exists idx_remote_devices_owner_id
  on public.remote_devices(owner_id);

drop policy if exists "remote_devices_owner_all" on public.remote_devices;
create policy "remote_devices_owner_all"
  on public.remote_devices
  for all
  to authenticated
  using ((select auth.uid()) = owner_id)
  with check ((select auth.uid()) = owner_id);

drop policy if exists "remote_broadcast_owner_rw" on realtime.messages;
create policy "remote_broadcast_owner_rw"
  on realtime.messages
  for all
  to authenticated
  using (
    realtime.messages.extension = 'broadcast'
    and realtime.topic() like ('remote:pc:' || (select auth.uid())::text || ':%')
  )
  with check (
    realtime.messages.extension = 'broadcast'
    and realtime.topic() like ('remote:pc:' || (select auth.uid())::text || ':%')
  );
