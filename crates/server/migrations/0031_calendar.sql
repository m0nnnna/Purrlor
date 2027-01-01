-- What is on in a Space, and who comes.
create table calendar (
    id uuid primary key,
    space uuid not null references spaces on delete cascade,
    title text not null,
    text text not null default '',
    start_at bigint not null,
    end_at bigint,
    -- When it is over, whether that was said or not.
    over_at bigint not null,
    channel uuid references channels on delete set null,
    place text not null default '',
    party text,
    listen boolean not null default false,
    by text not null,
    -- How many say so. In the copy of another server's Space that server counts.
    going bigint not null default 0,
    interested bigint not null default 0,
    -- What this server has told those who go: 0 nothing, 1 that it is soon, 2 that it begins.
    rung smallint not null default 0
);
create index calendar_space on calendar (space, over_at);
create index calendar_rung on calendar (start_at) where rung < 2;
-- In a copy only people of this server.
create table calendar_answers (
    event uuid not null references calendar on delete cascade,
    account uuid not null references accounts on delete cascade,
    going boolean not null,
    at bigint not null,
    primary key (event, account)
);
create index calendar_answers_account on calendar_answers (account);

-- Messages someone wants to be reminded of. Each stays until they take it off.
create table reminders (
    account uuid not null references accounts on delete cascade,
    message uuid not null,
    space uuid not null,
    channel uuid not null,
    at bigint not null,
    rung boolean not null default false,
    primary key (account, message)
);
create index reminders_rung on reminders (at) where not rung;
