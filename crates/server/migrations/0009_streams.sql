-- How someone streams. Without a row their key is the first one, and they have set nothing.
create table stream_setups (
    account uuid primary key references accounts on delete cascade,
    title text not null default '',
    -- A picture as apps get it, and its hash.
    cover bytea,
    cover_hash text,
    -- The stream key is made from this and the server's secret, so nobody who reads this table can stream.
    key uuid not null,
    -- Until when the key does nothing, after a stream was ended from an app, and whether an admin did that.
    rest bigint,
    rest_by_admin boolean not null default false
);
create index stream_setups_cover on stream_setups (cover_hash) where cover_hash is not null;
create table streams (
    id uuid primary key,
    n bigint generated always as identity unique,
    account uuid not null references accounts on delete cascade,
    title text not null,
    cover bytea,
    cover_hash text,
    at bigint not null,
    -- Which connection it comes from, in MediaMTX's words.
    source text not null,
    -- Since when nothing comes.
    away bigint,
    ended bigint,
    -- What was recorded has been made into a replay.
    ready boolean not null default false,
    -- The newest number in its chat.
    last bigint not null default 0
);
-- Nobody has two at a time.
create unique index streams_live on streams (account) where ended is null;
create index streams_account on streams (account, n);
create index streams_ended on streams (ended) where ended is not null;
create index streams_cover on streams (cover_hash) where cover_hash is not null;
create table stream_parts (
    stream uuid not null references streams on delete cascade,
    part integer not null,
    -- Its name in the stream's folder.
    file text not null,
    seconds integer not null,
    size bigint not null,
    primary key (stream, part)
);
create table stream_lines (
    id uuid primary key,
    stream uuid not null references streams on delete cascade,
    n bigint not null,
    changed bigint not null,
    at bigint not null,
    account uuid not null references accounts on delete cascade,
    text text not null,
    deleted boolean not null default false,
    unique (stream, n)
);
create index stream_lines_changed on stream_lines (stream, changed);
-- Who can't write in someone's chats. Without `until`, for good.
create table stream_mutes (
    streamer uuid not null references accounts on delete cascade,
    account uuid not null references accounts on delete cascade,
    until bigint,
    primary key (streamer, account)
);
