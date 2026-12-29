-- What numbers posts. Taking a number holds the row until the post is stored, so numbers appear in order:
-- once a page has been read up to one, no post with a lower one turns up later.
create table feed_clock (
    only_row boolean primary key default true check (only_row),
    last bigint not null default 0
);
insert into feed_clock default values;

create table posts (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    -- From the feed clock: the milliseconds when this server got it, or one more than the last.
    n bigint not null unique,
    -- When it was made, by its home server.
    at bigint not null,
    audience text not null check (audience in ('public', 'followers', 'space', 'only_me')),
    space uuid references spaces on delete cascade,
    text text not null,
    edited boolean not null default false,
    -- CBOR, as they are sent.
    files bytea,
    embeds bytea,
    mentions bytea,
    -- Links whose embed the author took away.
    unembed text[] not null default '{}',
    -- It reposts another, which `original` is while there is one.
    repost boolean not null default false,
    original uuid references posts on delete set null,
    -- A repost without a word.
    bare boolean not null default false,
    -- Kept here so that a page doesn't count.
    likes bigint not null default 0,
    comments bigint not null default 0,
    reposts bigint not null default 0,
    check ((audience = 'space') = (space is not null)),
    check (repost or (original is null and not bare))
);
-- What feeds read, each newest first.
create index posts_public on posts (n desc) where audience = 'public';
create index posts_account on posts (account, n desc) include (audience, space);
create index posts_files on posts (account, n desc) include (audience, space) where files is not null;
create index posts_space on posts (space, n desc) include (account) where space is not null;
create index posts_original on posts (original) where original is not null;
create unique index posts_bare on posts (account, original) where bare;

create table post_likes (
    post uuid not null references posts on delete cascade,
    account uuid not null references accounts on delete cascade,
    primary key (post, account)
);
create index post_likes_account on post_likes (account);

create table comments (
    id uuid primary key,
    post uuid not null references posts on delete cascade,
    -- Its place under the post.
    n bigint not null,
    account uuid not null references accounts on delete cascade,
    at bigint not null,
    text text not null,
    edited boolean not null default false,
    reply uuid references comments on delete set null,
    files bytea,
    mentions bytea,
    unique (post, n)
);
create index comments_account on comments (account);
create index comments_reply on comments (reply) where reply is not null;

-- What a post and its comments show. Whoever sees the post may see these.
create table post_media (
    post uuid not null references posts on delete cascade,
    comment uuid references comments on delete cascade,
    hash text not null references media,
    embed boolean not null
);
create index post_media_post on post_media (post);
create index post_media_comment on post_media (comment) where comment is not null;
create index post_media_hash on post_media (hash);

-- Deleted posts and comments, for a while, so that one sent again doesn't come back.
create table posts_gone (
    id uuid primary key,
    at timestamptz not null default now()
);

create table follows (
    account uuid not null references accounts on delete cascade,
    person uuid not null references accounts on delete cascade,
    primary key (account, person)
);
create index follows_person on follows (person);

-- Leaving a Space ends both of these.
create table space_follows (
    space uuid not null,
    account uuid not null,
    primary key (account, space),
    foreign key (space, account) references members on delete cascade
);
create index space_follows_space on space_follows (space);

create table posts_seen (
    space uuid not null,
    account uuid not null,
    n bigint not null,
    primary key (space, account),
    foreign key (space, account) references members on delete cascade
);

create table profiles (
    account uuid primary key references accounts on delete cascade,
    display text not null default '',
    bio text not null default '',
    color text not null default '',
    avatar text references media,
    -- CBOR of the file.
    banner bytea,
    -- CBOR of its blocks.
    page bytea
);

-- What a profile shows, to anyone with an account.
create table profile_media (
    account uuid not null references accounts on delete cascade,
    hash text not null references media,
    primary key (account, hash)
);
create index profile_media_hash on profile_media (hash);

-- What others did with someone's posts and comments.
create table activity (
    n bigint generated always as identity primary key,
    id uuid not null,
    account uuid not null references accounts on delete cascade,
    at bigint not null,
    what text not null,
    by uuid not null references accounts on delete cascade,
    post uuid not null references posts on delete cascade,
    comment uuid references comments on delete cascade,
    repost uuid references posts on delete cascade,
    seen boolean not null default false
);
create index activity_account on activity (account, n desc);
create index activity_unseen on activity (account, n) where not seen;
create index activity_post on activity (post);
create index activity_by on activity (by);
create index activity_comment on activity (comment) where comment is not null;
create index activity_repost on activity (repost) where repost is not null;

-- Members of Spaces there already may post, like those of new ones.
update roles set can = can || array['post.create'] where id = space and not 'post.create' = any(can);
