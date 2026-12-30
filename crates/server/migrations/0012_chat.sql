-- Reactions, pins, threads, polls, blocked words, reports, names in a Space and people who are blocked.

-- `marks` is what others did to a message, as apps are told it. The columns after it are for finding some.
alter table messages add thread uuid, add marks bytea, add pinned boolean not null default false, add replied bigint;
create index messages_thread on messages (thread, n) where thread is not null;
create index messages_pinned on messages (channel, n) where pinned;
create index messages_replied on messages (channel, replied) where replied is not null;

alter table members add nick text not null default '';

alter table spaces add words text[] not null default '{}';

create table blocks (
    account uuid not null references accounts on delete cascade,
    blocked uuid not null references accounts on delete cascade,
    primary key (account, blocked)
);
create index blocks_blocked on blocks (blocked);

create table reports (
    id uuid primary key,
    -- The Space whose moderators see it. The server's admins see them all.
    space uuid references spaces on delete set null,
    at bigint not null,
    by uuid not null references accounts on delete cascade,
    about bytea not null,
    -- As it was then: it may be gone since.
    author uuid not null,
    author_name text not null,
    place text not null,
    text text not null,
    reason text not null,
    done_by text,
    done_at bigint,
    outcome text
);
-- One person reports one thing once, until that is dealt with.
create unique index reports_once on reports (by, about) where done_at is null;
create index reports_space on reports (space, at, id);
create index reports_at on reports (at, id);

-- Files of messages another server showed someone without the messages being kept here, such as old pinned ones.
create table shown (
    account uuid not null references accounts on delete cascade,
    hash text not null references media on delete cascade,
    at bigint not null,
    primary key (account, hash)
);
create index shown_hash on shown (hash);
create index shown_at on shown (at);
