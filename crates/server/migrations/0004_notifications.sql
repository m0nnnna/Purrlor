-- Who a message mentions: as apps are told (`mentions`), and as the accounts and roles to count by
-- (`mentioned`). The Space's own ID, which is Member's, stands for everyone.
alter table messages add mentions bytea, add mentioned uuid[];
-- Counting someone's mentions looks only at messages that mention anybody.
create index messages_mentions on messages (channel, n) where mentioned is not null;

-- How much someone wants to hear. Leaving a Space takes these with it.
create table space_levels (
    space uuid not null,
    account uuid not null,
    level text not null check (level in ('all', 'mentions', 'nothing')),
    primary key (space, account),
    foreign key (space, account) references members on delete cascade
);

create table channel_levels (
    channel uuid not null references channels on delete cascade,
    account uuid not null,
    space uuid not null,
    level text not null check (level in ('all', 'mentions', 'nothing')),
    primary key (channel, account),
    foreign key (space, account) references members on delete cascade
);
create index channel_levels_member on channel_levels (space, account);

create index space_levels_all on space_levels (space) where level = 'all';
create index channel_levels_all on channel_levels (channel) where level = 'all';

-- Security changes their person hasn't said they've seen. Events are dropped after a month; these aren't.
create table security_notes (
    account uuid not null references accounts on delete cascade,
    n bigint not null,
    at bigint not null,
    what text not null,
    -- The session it was done from.
    session uuid,
    primary key (account, n)
);

-- Where to push. One for each session, and gone with it.
create table push_subscriptions (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    session uuid not null unique references sessions on delete cascade,
    endpoint text not null,
    p256dh bytea not null,
    auth bytea not null,
    made_at timestamptz not null default now()
);
create index push_subscriptions_account on push_subscriptions (account);
create index push_subscriptions_endpoint on push_subscriptions (endpoint);
