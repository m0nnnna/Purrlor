-- Who shares a screen in a call, as their own app says.
alter table calls add column screen boolean not null default false;
