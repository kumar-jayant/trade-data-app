-- Disposable Postgres only. Mimic the Supabase role and auth.uid() boundary.
begin;
create role authenticated;
create role anon;
create schema auth;
create table auth.users(id uuid primary key);
insert into auth.users values ('00000000-0000-0000-0000-000000000001'),('00000000-0000-0000-0000-000000000002');
create function auth.uid() returns uuid language sql stable as $$ select current_setting('app.test_user')::uuid $$;
grant usage on schema auth to authenticated;
\ir ../supabase/schema.sql
set role authenticated;
set app.test_user='00000000-0000-0000-0000-000000000001';
do $$
declare
 k text := repeat('a',32);
 b jsonb := '{"name":"Demo","status":"New prospect","people":[],"activities":[],"tasks":[],"notes":"","summary":""}';
begin
 if public.save_trade_lead(k,0,b)<>1 then raise exception 'create failed'; end if;
 if public.save_trade_lead(k,0,b)<>0 then raise exception 'duplicate accepted'; end if;
 if public.save_trade_lead(k,1,b||'{"notes":"mobile"}')<>2 then raise exception 'update failed'; end if;
 if public.save_trade_lead(k,1,b)<>0 then raise exception 'stale write accepted'; end if;
 if (select body->>'notes' from public.trade_leads where key=k)<>'mobile' then raise exception 'unexpected data'; end if;
end $$;
insert into public.trade_status(state) values('CAPTCHA');
insert into public.trade_devices(token) values('demo');
set app.test_user='00000000-0000-0000-0000-000000000002';
do $$
begin
 if exists(select from public.trade_leads) or exists(select from public.trade_status) or exists(select from public.trade_devices)
 then raise exception 'cross-account read'; end if;
 if public.save_trade_lead(repeat('a',32),2,'{}')<>0 then raise exception 'cross-account write'; end if;
end $$;
rollback;
