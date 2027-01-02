-- What a server's admin needs to know and do from time to time (docs/server.md).

-- What went wrong, in the server and in people's browsers. The same thing again is one row with a higher count.
create table errors (
    key text primary key,
    source text not null check (source in ('server', 'web')),
    message text not null,
    stack text not null default '',
    -- The kind of page it happened on, in a browser.
    place text not null default '',
    version text not null default '',
    -- What the last person who met it was shown.
    reference text not null default '',
    first bigint not null,
    last bigint not null,
    count bigint not null default 1,
    -- When it happened lately.
    recent bigint[] not null
);
create index errors_last on errors (last);

-- Files that nobody is given any more, whatever shows them. It is about what the file holds, so the same one
-- uploaded again is meant too.
create table taken_down (
    hash text primary key,
    at bigint not null,
    by uuid references accounts on delete set null,
    reason text not null default '',
    -- Its bytes are gone for good.
    deleted boolean not null default false
);

-- Not everything that the command line wants done is about someone.
alter table orders alter account drop not null;

-- With the server's secret, this makes the token that opens the numbers for Prometheus. A new one ends the old token.
alter table settings add metrics_key uuid not null default gen_random_uuid();
