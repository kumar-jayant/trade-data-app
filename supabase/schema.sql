-- Apply in a dedicated project. The RPC is the only client write path for leads.
create table if not exists public.trade_leads (
 owner_id uuid not null default auth.uid() references auth.users(id) on delete cascade,
 key text not null check (key ~ '^[a-f0-9]{32}$'),
 rev bigint not null default 1 check (rev>0),
 body jsonb not null check (jsonb_typeof(body)='object' and body ?& array['name','status','people','tasks','activities','notes','summary']),
 primary key(owner_id,key)
);
create table if not exists public.trade_status (
 owner_id uuid primary key default auth.uid() references auth.users(id) on delete cascade,
 state text not null, changed timestamptz not null default now()
);
create table if not exists public.trade_devices (
 owner_id uuid not null default auth.uid() references auth.users(id) on delete cascade,
 token text not null, primary key(owner_id,token)
);
alter table public.trade_leads enable row level security;
alter table public.trade_status enable row level security;
alter table public.trade_devices enable row level security;
revoke all on public.trade_leads, public.trade_status, public.trade_devices from anon,authenticated,public;
grant select on public.trade_leads to authenticated;
grant select,insert,update on public.trade_status to authenticated;
grant select,insert,delete on public.trade_devices to authenticated;
drop policy if exists read_own on public.trade_leads;
create policy read_own on public.trade_leads for select to authenticated using (owner_id=auth.uid());
drop policy if exists own_status on public.trade_status;
create policy own_status on public.trade_status to authenticated using (owner_id=auth.uid()) with check(owner_id=auth.uid());
drop policy if exists own_device on public.trade_devices;
create policy own_device on public.trade_devices to authenticated using (owner_id=auth.uid()) with check(owner_id=auth.uid());

create or replace function public.save_trade_lead(k text, base bigint, payload jsonb)
returns bigint language plpgsql security definer set search_path='' as $$
declare result bigint;
begin
 if auth.uid() is null then raise exception 'Sign in first'; end if;
 if base = 0 then
   insert into public.trade_leads(owner_id,key,body) values(auth.uid(),k,payload)
   on conflict do nothing returning rev into result;
 else
   update public.trade_leads set rev=rev+1,body=payload
   where owner_id=auth.uid() and key=k and rev=base returning rev into result;
 end if;
 return coalesce(result,0);
end $$;
revoke all on function public.save_trade_lead(text,bigint,jsonb) from public,anon;
grant execute on function public.save_trade_lead(text,bigint,jsonb) to authenticated;
