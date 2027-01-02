-- Other servers: `docs/protocol.md`, "Between servers".

-- Those an admin here has approved, with the key they are known by.
create table peers (
    id uuid primary key,
    domain text not null unique,
    -- Where it is reached: https://purr.example
    origin text not null,
    key bytea not null,
    -- Whether each side's Everyone feed is to have the other's public posts. It takes both.
    everyone boolean not null default false,
    theirs boolean not null default false,
    -- Where its calls are, which the web app's page has to be allowed to connect to.
    calls text,
    -- How far this server is in the list of what changed there.
    epoch integer not null default 0,
    news bigint not null default 0,
    added_at timestamptz not null default now(),
    heard_at timestamptz,
    -- Set by the command line. The running server clears up what is left of it, and then deletes this.
    removed boolean not null default false
);

-- People of other servers have an account here that nobody can sign in to. Their name is `luna:other.example`,
-- which can't be anyone's here. `vouched` says that their own server told of them, and not another one.
alter table accounts add server text, add vouched boolean not null default true;
alter table accounts add check ((server is null) = (position(':' in name) = 0)), add check (server is null or (password = '' and not admin));
create index accounts_server on accounts (server) where server is not null;

-- A copy of another server's Space or DM: the same tables and numbers, kept by `peers::copy`. `epoch` is the
-- one of its log at home. The one in `logs` is this server's own, for its apps.
alter table spaces add home text, add epoch integer not null default 0;
alter table logs add copied boolean not null default false;
create index spaces_home on spaces (home) where home is not null;
-- Messages of a copied channel are all here from this number on. 0 is all there are.
alter table channels add held_from bigint not null default 0;
create index channels_held on channels (id) where held_from > 0;
-- Someone may see other channels after this event though it isn't about a channel or role.
alter table events add shapes boolean not null default false;

-- Who of this server asked to be in a copied Space. Its home can't put anyone else in.
create table joins (
    space uuid not null,
    account uuid not null references accounts on delete cascade,
    primary key (space, account)
);

-- Devices of people elsewhere have no session here.
alter table devices drop constraint devices_session_fkey, add here uuid references sessions on delete cascade;
update devices set here = session;

-- Files that are still elsewhere, and where. `lent`: they came with something done here by someone there, and are
-- asked for as that and not in the name of whoever looks at them.
alter table media add here boolean not null default true, add source text, add lent boolean not null default false;
-- Files of people here that went with something they did elsewhere, so that server may fetch them.
create table lent (
    hash text not null references media on delete cascade,
    server text not null,
    at timestamptz not null default now(),
    primary key (hash, server)
);

-- Posts that belong to another server. A copy nobody needs goes some days after it was last shown.
alter table posts add home text, add shown_at timestamptz not null default now();
create index posts_home on posts (home) where home is not null;
-- Which posts here a server has seen without being told of them, so that it hears when they change.
create table posts_lent (
    post uuid not null references posts on delete cascade,
    server text not null,
    at timestamptz not null default now(),
    primary key (post, server)
);
-- Files of comments, which aren't copied, as they were shown.
alter table post_media add passing boolean not null default false;

-- What happened elsewhere, where the comment or repost it is about stays. `said` is how that begins.
alter table activity add about uuid, add said text;
create unique index activity_told on activity (id) where said is not null;

-- Something other servers may have a copy of has changed: a post, a story, how someone is shown, or their keys. Triggers write it, so that no way to change it is
-- forgotten, and one task numbers it: what is numbered can be read in order, with nothing turning up behind.
create table touched (
    id bigint generated always as identity primary key,
    what text not null,
    about uuid not null
);
create sequence news_n;
create table news (
    n bigint not null unique,
    what text not null,
    about uuid not null,
    primary key (what, about)
);
alter table settings add epoch integer not null default 1;

create function touch() returns trigger language plpgsql as $$
begin
    if exists (select from peers) then
        if tg_table_name = 'profiles' then
            insert into touched (what, about) values ('person', new.account);
        elsif tg_table_name = 'members' then
            -- Those who share a Space with them now have to know how they are shown.
            insert into touched (what, about) select unnest(array['person', 'keys']), id from accounts where id = new.account and server is null;
        elsif tg_table_name in ('devices', 'account_keys') then
            insert into touched (what, about) values ('keys', coalesce(new.account, old.account));
        elsif tg_table_name = 'stories' then
            insert into touched (what, about) values ('story', coalesce(new.id, old.id));
        elsif coalesce(new.home, old.home) is null then
            insert into touched (what, about) values ('post', coalesce(new.id, old.id));
        end if;
    end if;
    return null;
end $$;
create trigger touch_posts after insert or update or delete on posts for each row execute function touch();
create trigger touch_stories after insert or delete on stories for each row execute function touch();
create trigger touch_profiles after insert or update on profiles for each row execute function touch();
create trigger touch_members after insert on members for each row execute function touch();
create trigger touch_devices after insert or delete on devices for each row execute function touch();
create trigger touch_keys after insert on account_keys for each row execute function touch();

-- What waits for another server, in order.
create table outbox (
    id bigint generated always as identity primary key,
    peer uuid not null references peers on delete cascade,
    at bigint not null,
    data bytea not null
);
create index outbox_peer on outbox (peer, id);
