-- A video is a post with a title. Its file is in `files`, and its thumbnail in `post_media` like that.
alter table posts add title text, add duration integer, add thumbnail bytea, add views bigint not null default 0;
alter table posts add search tsvector generated always as (to_tsvector('simple', search_words(case when title is not null then title || ' ' || text else '' end))) stored;
-- The lists of videos, each in order.
create index posts_watch on posts (n) where title is not null and audience = 'public';
create index posts_videos on posts (account, n) include (audience, space) where title is not null;
create index posts_videos_space on posts (space, n) where title is not null;
create index posts_video_search on posts using gin (search) where title is not null;
-- Only what it takes to count a person once a day. Yesterday's are deleted.
create table post_views (
    post uuid not null references posts on delete cascade,
    account uuid not null references accounts on delete cascade,
    day integer not null,
    primary key (day, post, account)
);
create index post_views_post on post_views (post);
create table stories (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    at bigint not null,
    text text not null,
    -- The file as apps get it, and its hash.
    file bytea,
    hash text
);
create index stories_account on stories (account, at);
create index stories_at on stories (at);
create index stories_hash on stories (hash) where hash is not null;
create table stories_seen (
    story uuid not null references stories on delete cascade,
    account uuid not null references accounts on delete cascade,
    primary key (account, story)
);
create index stories_seen_story on stories_seen (story);
