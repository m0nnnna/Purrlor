-- One row per file, named by the BLAKE3 of its bytes. The bytes are in the folder PURRLOR_MEDIA says.
create table media (
    hash text primary key,
    type text not null,
    size bigint not null,
    -- Of pictures, from the content. 0 for the rest.
    width integer not null default 0,
    height integer not null default 0,
    blur text not null default '',
    thumb boolean not null default false,
    animated boolean not null default false
);

-- Who uploaded what in the last day, which is what lets them use it. The size a video claims is theirs
-- and not the file's, so that nobody learns that someone else has the same one.
create table uploads (
    account uuid not null references accounts on delete cascade,
    hash text not null references media,
    width integer not null,
    height integer not null,
    at timestamptz not null default now(),
    primary key (account, hash)
);
create index uploads_hash on uploads (hash);

alter table messages
    -- CBOR, as they are sent.
    add files bytea,
    add embeds bytea,
    -- Links whose embed the sender took away.
    add unembed text[] not null default '{}',
    add linked boolean not null default false;
update messages set linked = text ~ 'https?://';

-- What a message shows: with a message, this is the permission to see a file.
create table message_media (
    message uuid not null references messages on delete cascade,
    hash text not null references media,
    embed boolean not null,
    primary key (message, hash, embed)
);
create index message_media_hash on message_media (hash);

create table emotes (
    id uuid primary key,
    space uuid not null references spaces on delete cascade,
    name text not null,
    media text not null references media,
    unique (space, name)
);
create index emotes_media on emotes (media);

-- What search reads. Words are kept as they are written, in every language: nothing is cut to an English stem.
-- Writing without spaces between words gets one between every two letters, so that a word can be found in it.
create function search_words(said text) returns text language sql immutable parallel safe as $$
    select regexp_replace(
        regexp_replace(
            regexp_replace(said, '<:([a-z0-9_]+):[0-9a-f]{64}>', ' \1 ', 'g'),
            '([\u0e00-\u0eff\u1000-\u109f\u1780-\u17ff\u3040-\u30ff\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff])', ' \1 ', 'g'),
        '[!-/:-@\[-`{-~\u2010-\u206f\u3000-\u303f\uff01-\uff0f\uff1a-\uff20]+', ' ', 'g')
$$;
alter table messages add search tsvector generated always as (to_tsvector('simple', search_words(text))) stored;
create index messages_search on messages using gin (search);
-- For searches that only filter, newest first.
create index messages_newest on messages (channel, at desc, id desc);
