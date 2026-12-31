-- What is not safe for work: as its author says, and as a moderator does. A moderator of this server can also mark
-- the copy of a post from another server. What that server says of it is in `nsfw` then.
alter table posts add nsfw boolean not null default false, add nsfw_forced boolean not null default false;
alter table comments add nsfw boolean not null default false, add nsfw_forced boolean not null default false;

-- Hidden by a moderator: of this server, or where the post is at home.
alter table posts add hidden boolean not null default false, add hidden_there boolean not null default false;
alter table posts add shut boolean not null generated always as (hidden or hidden_there) stored;
create index posts_shut on posts (n desc) where shut;

-- Whether someone still sees a hidden post: its author, and whoever could show it again. This has to say the same as
-- `can` in the protocol does of `message.delete` in a Space.
create function sees_hidden(who uuid, author uuid, there uuid) returns boolean language sql stable as $$
    select who = author or case
        when there is null then exists (select from accounts where id = who and admin)
        else exists (select from spaces where id = there and owner = who)
            or exists (
                select from members m join roles r on r.space = m.space
                where m.space = there and m.account = who and r.can && array['message.delete', 'admin']
                    and (r.id = m.space or exists (select from member_roles h where h.space = m.space and h.account = who and h.role = r.id)))
    end
$$;

-- What someone wants covered for themselves: posts, comments and messages, by ID.
create table nsfw_mine (
    account uuid not null references accounts on delete cascade,
    id uuid not null,
    at bigint not null,
    primary key (account, id)
);
