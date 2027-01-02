-- What a server has for everyone: emotes, badges and bug reports.

-- Those of other servers are a copy, with the server they are of.
create table server_emotes (
    id uuid primary key,
    server text,
    account uuid references accounts on delete cascade,
    by text not null,
    name text not null,
    media text not null,
    used text not null default 'emote',
    -- An admin took it out. It stays, so that the same picture can't be shared again.
    hidden boolean not null default false,
    at bigint not null,
    check ((server is null) = (account is not null))
);
create unique index server_emotes_name on server_emotes (coalesce(server, ''), name) where not hidden;
create index server_emotes_media on server_emotes (media);
create index server_emotes_account on server_emotes (account);

-- Whether someone may share emotes with everyone.
alter table accounts add column may_share boolean not null default true;

create table badges (
    id uuid primary key,
    server text,
    text text not null,
    color text not null,
    at bigint not null
);
-- The place is the one they chose, or null if they don't wear it.
create table badge_given (
    badge uuid not null references badges on delete cascade,
    account uuid not null references accounts on delete cascade,
    place integer,
    primary key (account, badge)
);
-- Of people of other servers, as those say.
create table badge_there (
    server text not null,
    name text not null,
    badges uuid[] not null,
    primary key (server, name)
);
-- When another server was last asked, and which of its answers is here.
create table directories (
    server text primary key,
    mark text not null,
    at bigint not null
);

create table bug_reports (
    id uuid primary key,
    at bigint not null,
    account uuid references accounts on delete set null,
    by text not null,
    project text not null,
    text text not null,
    -- What it was sent from: "browser, 3.0.0".
    app text not null default '',
    space text not null default '',
    done_at bigint,
    done_by text,
    reason text not null default ''
);
create index bug_reports_at on bug_reports (at desc);
alter table settings add column bug_projects text;
