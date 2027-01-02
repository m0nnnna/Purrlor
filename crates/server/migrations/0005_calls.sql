-- Who is in which voice channel, as LiveKit says. An account is in one at a time.
create table calls (
    account uuid primary key references accounts on delete cascade,
    space uuid not null references spaces on delete cascade,
    channel uuid not null references channels on delete cascade,
    -- When they got there, by LiveKit's clock in milliseconds. Of two places, the later one is right.
    since bigint not null
);
create index calls_space on calls (space);
create index calls_channel on calls (channel);

-- Kept from speaking. Apart from members, so that leaving and coming back doesn't end it.
create table voice_mutes (
    space uuid not null references spaces on delete cascade,
    account uuid not null references accounts on delete cascade,
    primary key (space, account)
);
