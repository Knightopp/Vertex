-- Vertex Remote — Short Unique PC Device Code table (`VTX-XXXX-XXXX`).
-- Applied to `fpzbupubmmryjjnyfear` so phones look up a PC by typing its short code instead of pasting JSON.

create table if not exists public.remote_pcs (
  pc_code text primary key,
  owner_id uuid not null references auth.users(id) on delete cascade,
  pc_id text not null unique,
  pc_name text not null,
  pc_pubkey_spki_b64 text not null,
  lan_addr text,
  tls_cert_sha256 text,
  updated_at timestamptz not null default now()
);

create index if not exists idx_remote_pcs_owner_id on public.remote_pcs(owner_id);

alter table public.remote_pcs enable row level security;

drop policy if exists "remote_pcs_owner_all" on public.remote_pcs;
create policy "remote_pcs_owner_all"
  on public.remote_pcs
  for all
  to authenticated
  using ((select auth.uid()) = owner_id)
  with check ((select auth.uid()) = owner_id);
