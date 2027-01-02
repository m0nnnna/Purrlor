-- Finding other servers by themselves: `docs/protocol.md`, "Relays".

-- The relay that told of a peer. None for one that an admin here approved, which no relay has a say in.
alter table peers add relay text;

-- Servers an admin here wants nothing to do with, whatever a relay says.
create table peer_blocks (
    domain text primary key,
    at timestamptz not null default now()
);

-- The relays this server uses, by name.
create table relays (
    domain text primary key,
    next_at timestamptz not null default now(),
    -- When it last answered, and what was wrong the last time, if anything.
    heard_at timestamptz,
    trouble text not null default '',
    tries integer not null default 0,
    -- Set by the command line. The running server says goodbye, and then deletes this.
    leaving boolean not null default false
);

-- What this server is for others. `chosen` once somebody said what they want, which the setup asks once.
create table relay_own (
    one boolean primary key default true check (one),
    open text not null default 'off' check (open in ('off', 'on', 'ask')),
    chosen boolean not null default false
);
insert into relay_own default values;

-- The servers that use this one as their relay.
create table relay_nodes (
    domain text primary key,
    key bytea,
    state text not null check (state in ('listed', 'waiting', 'blocked')),
    since timestamptz not null default now(),
    heard_at timestamptz
);
