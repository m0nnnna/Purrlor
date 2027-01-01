-- What the author of a post warns of, in their own words. Such a post has `nsfw` too.
alter table posts add warning text not null default '';
