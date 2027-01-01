-- What someone wants to hear of besides what each Space and channel is set to. No row: everything.
create table hearing (
    account uuid primary key references accounts on delete cascade,
    likes boolean not null default true,
    comments boolean not null default true,
    follows boolean not null default true,
    -- Words that count as a mention of them, wherever they are said.
    words text[] not null default '{}'
);

-- Posts someone wants to hear no more of.
create table post_mutes (
    account uuid not null references accounts on delete cascade,
    post uuid not null,
    primary key (account, post)
);

-- What happened to someone is also that they were followed, mentioned or answered in a channel. Those have no post.
alter table activity alter column post drop not null;
alter table activity add message uuid references messages on delete cascade, add space uuid references spaces on delete cascade,
    add channel uuid references channels on delete cascade, add place bigint;
create unique index activity_message on activity (message, account) where message is not null;
create unique index activity_follow on activity (account, by) where what = 'follow';
-- Reading a channel is done all the time, and mostly there is nothing of it here.
create index activity_channel on activity (account, channel) where channel is not null and not seen;
create index activity_space on activity (space) where space is not null;
create index activity_in on activity (channel) where channel is not null;
