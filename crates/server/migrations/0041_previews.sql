-- How someone wants to see links, `all`, `cards` or `links`, and whether this server may look up those they send in DMs.
alter table accounts add previews text not null default 'all', add preview_dms boolean not null default false;
