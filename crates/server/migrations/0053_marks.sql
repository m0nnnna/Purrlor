-- A post can show a comment, as it can show another post: `of_comment`, which is on `of_post`. Neither has to be here.
alter table posts add of_comment uuid, add of_post uuid;
alter table posts add check ((of_comment is null) = (of_post is null)), add check (of_comment is null or (repost and original is null));
create index posts_of_comment on posts (of_comment) where of_comment is not null;
create index posts_of_post on posts (of_post) where of_post is not null;
create unique index posts_bare_comment on posts (account, of_comment) where bare and of_comment is not null;
alter table comments add reposts bigint not null default 0;

-- Comments on posts of other servers that are shown so here, as their server last said they are.
create table comments_away (
    comment uuid primary key,
    post uuid not null,
    home text not null,
    -- Only for the members of this Space.
    space uuid,
    -- CBOR, a `Remark`.
    remark bytea not null
);
-- Which comments here a server holds that way, so that it hears when they change.
create table comments_lent (
    comment uuid not null,
    server text not null,
    primary key (comment, server)
);

-- Whoever reposts a comment or takes that back, in whatever way a post comes and goes.
create function count_remark() returns trigger language plpgsql as $$
begin
    if tg_op = 'INSERT' then
        update comments set reposts = reposts + 1 where id = new.of_comment;
    else
        update comments set reposts = reposts - 1 where id = old.of_comment;
    end if;
    return null;
end $$;
create trigger remark_made after insert on posts for each row when (new.of_comment is not null and new.home is null) execute function count_remark();
create trigger remark_gone after delete on posts for each row when (old.of_comment is not null and old.home is null) execute function count_remark();

-- A bare repost of nothing is nothing, and any other goes on without the comment.
create function drop_remark(gone uuid) returns void language plpgsql as $$
begin
    insert into posts_gone (id) select id from posts where of_comment = gone and bare and home is null on conflict do nothing;
    delete from posts where of_comment = gone and bare;
    update posts set of_comment = null, of_post = null where of_comment = gone;
end $$;
create function comment_away_gone() returns trigger language plpgsql as $$
begin
    perform drop_remark(old.comment);
    return null;
end $$;
create trigger comments_away_gone after delete on comments_away for each row execute function comment_away_gone();

-- Other servers hear of a comment they hold, and of the posts here that show it.
create function touch_comment() returns trigger language plpgsql as $$
begin
    if exists (select from peers) then
        insert into touched (what, about) select 'comment', old.id where exists (select from comments_lent where comment = old.id);
        if tg_op = 'UPDATE' then
            insert into touched (what, about) select 'post', id from posts where of_comment = old.id and home is null;
        end if;
    end if;
    if tg_op = 'DELETE' then
        delete from comments_lent where comment = old.id;
        perform drop_remark(old.id);
    end if;
    return null;
end $$;
create trigger touch_comments_gone after delete on comments for each row execute function touch_comment();
create trigger touch_comments after update of text, files, nsfw, nsfw_forced on comments for each row execute function touch_comment();
-- The same when other people than before may see the post it is on.
create function touch_remarks() returns trigger language plpgsql as $$
begin
    if exists (select from peers) then
        insert into touched (what, about) select 'comment', c.id from comments c where c.post = new.id and exists (select from comments_lent where comment = c.id);
        insert into touched (what, about) select 'post', id from posts where of_post = new.id and home is null;
    end if;
    return null;
end $$;
create trigger touch_remarks after update of audience, open, hidden on posts for each row
    when (new.home is null and (new.audience, new.open, new.hidden) is distinct from (old.audience, old.open, old.hidden)) execute function touch_remarks();

-- A repost with words of its own, and one of a comment, where it is told.
alter table activity add quote boolean not null default false, add remark boolean not null default false;
update activity x set quote = true from posts r where r.id = x.repost and not r.bare;
