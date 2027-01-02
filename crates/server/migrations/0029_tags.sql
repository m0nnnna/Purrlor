-- Hashtags, searching posts, and the post someone has pinned to their profile.

-- `#` and letters, digits or `_`, with a letter among them: not `C#`, `#1` or the end of a link. As
-- `text::tagged` in the protocol crate finds them. The collation is named so that every server agrees on what
-- a letter is.
create function post_tags(said text) returns text[] language sql immutable parallel safe as $$
    select coalesce(array_agg(distinct lower(m[1] collate pg_c_utf8)), '{}')
    from regexp_matches(said collate pg_c_utf8, '(?<![[:alnum:]_&#/])#([[:alnum:]_]*[[:alpha:]][[:alnum:]_]*)', 'g') m
    where length(m[1]) <= 64
$$;

-- Until now only videos could be searched.
alter table posts drop column search;
alter table posts
    add search tsvector generated always as (to_tsvector('simple', search_words(coalesce(title || ' ', '') || text))) stored,
    add tags text[] not null generated always as (post_tags(coalesce(title || ' ', '') || text)) stored;
create index posts_video_search on posts using gin (search) where title is not null;
create index posts_search on posts using gin (search);
create index posts_tags on posts using gin (tags);

alter table profiles add pinned uuid references posts on delete set null;
create index profiles_pinned on profiles (pinned) where pinned is not null;
