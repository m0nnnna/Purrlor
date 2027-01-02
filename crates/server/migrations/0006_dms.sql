-- A DM is a Space nobody runs, with one channel. Two people have one DM between them, ever.
alter table spaces add dm text check (dm in ('pair', 'group')), add pair uuid[];
create unique index spaces_pair on spaces (pair) where pair is not null;

-- What a DM's message is encrypted in. Its `text` is empty.
alter table messages add secret bytea;

-- An account's public keys. `backup` is its secret, which only the person's recovery key opens.
create table account_keys (
    account uuid primary key references accounts on delete cascade,
    identity bytea not null,
    archive bytea not null,
    signed bytea not null,
    backup bytea
);

-- Sessions that can read DMs. Gone with the session.
create table devices (
    session uuid primary key references sessions on delete cascade,
    account uuid not null references account_keys on delete cascade,
    key bytea not null,
    signed bytea not null
);
create index devices_account on devices (account);

-- MLS key packages. Each is given out once, but for the last one.
create table key_packages (
    id bigint generated always as identity primary key,
    session uuid not null references devices on delete cascade,
    package bytea not null,
    last boolean not null default false
);
create unique index key_packages_last on key_packages (session) where last;
create index key_packages_session on key_packages (session, id);

-- Sessions that ask the account's other devices for its secret, and the answer.
create table device_asks (
    session uuid primary key references sessions on delete cascade,
    account uuid not null references accounts on delete cascade,
    key bytea not null,
    at bigint not null,
    given bytea
);
create index device_asks_account on device_asks (account);

-- Each DM's newest MLS group: its number, the way in, and the devices it was made for.
create table dm_groups (
    space uuid primary key references spaces on delete cascade,
    number bigint not null,
    welcome bytea not null,
    sessions uuid[] not null
);
