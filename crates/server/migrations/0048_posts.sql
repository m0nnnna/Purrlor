-- What the author of a post warns of, in their own words. Such a post has `nsfw` too.
alter table posts add warning text not null default '';

-- A Space that anyone may join can show its posts to people who aren't in it. `open` is on each post they may see: one that was
-- written while that was so, until it isn't any more. None of those that are here is.
alter table spaces add open_posts boolean not null default false check (not open_posts or public);
alter table posts add open boolean not null default false check (not open or audience = 'space');
-- The Space of another server it is from, when nobody here is in that, and its name.
alter table posts add of_space uuid, add place text not null default '';
create index posts_of_space on posts (of_space, n desc) where of_space is not null;
-- What the feeds of everyone read.
drop index posts_public, posts_watch;
create index posts_public on posts (n desc) where audience in ('public', 'signed_in') or open;
create index posts_watch on posts (n) where title is not null and (audience in ('public', 'signed_in') or open);

-- One can follow a Space without being in it, also one of another server that isn't in `spaces` here.
alter table space_follows drop constraint space_follows_space_account_fkey, add foreign key (account) references accounts on delete cascade, add home text;
-- Leaving one still ends it, and so does its end.
create function unfollow() returns trigger language plpgsql as $$
begin
    if tg_table_name = 'members' then
        delete from space_follows where space = old.space and account = old.account;
    elsif old.home is null then
        delete from space_follows where space = old.id;
    end if;
    return null;
end $$;
create trigger unfollow_members after delete on members for each row execute function unfollow();
create trigger unfollow_spaces after delete on spaces for each row execute function unfollow();

-- People who look after the shared emotes without being admins.
alter table accounts add keeps_emotes boolean not null default false;
