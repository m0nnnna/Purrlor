create table accounts (
    id uuid primary key,
    -- The part before the colon, in small letters. Never used again for someone else.
    name text not null unique,
    password text not null,
    admin boolean not null default false,
    created_at timestamptz not null default now()
);

create table sessions (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    -- SHA-256 of the token, so a copy of this table signs nobody in.
    token bytea not null unique,
    app text not null,
    created_at timestamptz not null default now(),
    used_at timestamptz not null default now(),
    -- The last time this person proved it was them, here.
    confirmed_at timestamptz not null default now()
);
create index sessions_account on sessions (account);

create table passkeys (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    credential bytea not null unique,
    name text not null,
    key jsonb not null,
    created_at timestamptz not null default now(),
    used_at timestamptz
);
create index passkeys_account on passkeys (account);

create table authenticators (
    account uuid primary key references accounts on delete cascade,
    -- Encrypted with the server's key, which isn't in the database.
    secret bytea not null,
    -- The last 30-second step a code was taken for: each works once.
    last_step bigint not null
);

create table recovery_codes (
    account uuid not null references accounts on delete cascade,
    -- HMAC with the server's key.
    code bytea not null,
    used_at timestamptz,
    primary key (account, code)
);

create table settings (
    only_row boolean primary key default true check (only_row),
    second_step_for text not null default 'nobody' check (second_step_for in ('nobody', 'admins', 'everyone'))
);
insert into settings default values;

create table server_audit (
    id bigint generated always as identity primary key,
    at timestamptz not null default now(),
    by uuid not null references accounts,
    action text not null,
    about uuid references accounts
);

-- One row per log. Taking its lock is what puts a log's writes in line.
create table logs (
    id text primary key,
    epoch integer not null default 1,
    last bigint not null default 0,
    -- Events before this number were dropped for age.
    first bigint not null default 1
);

create table events (
    log text not null references logs on delete cascade,
    n bigint not null,
    at bigint not null,
    by text not null,
    channel uuid,
    -- The message it is about, so deleting that can delete these too.
    message uuid,
    kind text not null,
    data bytea not null,
    primary key (log, n)
);
create index events_message on events (message) where message is not null;
create index events_at on events (at);

create table spaces (
    id uuid primary key,
    name text not null,
    owner uuid not null references accounts
);

create table members (
    space uuid not null references spaces on delete cascade,
    account uuid not null references accounts on delete cascade,
    -- The Space's number when they joined: what was there before isn't unread.
    since bigint not null,
    primary key (space, account)
);
create index members_account on members (account);

create table channels (
    id uuid primary key,
    space uuid not null references spaces on delete cascade,
    name text not null,
    position integer not null
);
create index channels_space on channels (space);

create table messages (
    id uuid primary key,
    channel uuid not null references channels on delete cascade,
    n bigint not null,
    changed bigint not null,
    at bigint not null,
    by text not null,
    text text not null,
    reply uuid,
    edited boolean not null default false,
    deleted boolean not null default false
);
create unique index messages_order on messages (channel, n);
create index messages_changed on messages (channel, changed);

create table read_markers (
    account uuid not null references accounts on delete cascade,
    channel uuid not null references channels on delete cascade,
    n bigint not null,
    primary key (account, channel)
);
