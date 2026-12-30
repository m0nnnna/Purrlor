-- What came from the server before this one: `purrlor-server import`, docs/importing.md.

-- Whoever has no password here yet is asked for the one they had there, under this name.
create table old_people (
    account uuid primary key references accounts on delete cascade,
    name text not null
);

-- Files that were fetched, so that doing it again doesn't fetch them again. `keep` are those of things that
-- have no place here yet.
create table old_files (
    address text primary key,
    hash text not null references media on delete cascade,
    keep boolean not null default false
);
create index old_files_hash on old_files (hash);

-- And those things, as they were.
create table old_data (
    id bigint generated always as identity primary key,
    account uuid not null references accounts on delete cascade,
    what text not null,
    data jsonb not null
);
create index old_data_account on old_data (account, what);

-- How far each Space's log was then.
create table old_spaces (
    space uuid primary key references spaces on delete cascade,
    last bigint not null
);

create table old_imports (
    only_row boolean primary key default true check (only_row),
    at timestamptz not null default now(),
    feed bigint not null,
    counts jsonb not null
);
