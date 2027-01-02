-- Clients who agreed to be named on what an artist is making for them. That holds for what it is called now.
create table commission_agreed (
    account uuid not null references accounts on delete cascade,
    job uuid not null,
    client uuid not null references accounts on delete cascade,
    title text not null,
    primary key (account, job, client)
);
create index commission_agreed_client on commission_agreed (client);

-- Who wants to hear when an artist takes commissions again.
create table commission_waits (
    account uuid not null references accounts on delete cascade,
    artist uuid not null references accounts on delete cascade,
    primary key (artist, account)
);
create index commission_waits_account on commission_waits (account);
create unique index activity_open on activity (account, by) where what = 'open';
