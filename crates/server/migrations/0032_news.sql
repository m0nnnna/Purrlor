-- What everyone in a Space should know.
create table space_news (
    space uuid primary key references spaces on delete cascade,
    text text not null,
    at bigint not null,
    by text not null
);
-- When it was last written for everyone to see, and what each person has seen of it.
alter table spaces add news bigint not null default 0;
alter table posts_seen alter n set default 0, add news bigint not null default 0;

alter table channels add nsfw boolean not null default false, add no_players boolean not null default false;

-- The order someone wants their Spaces in.
create table space_order (
    account uuid primary key references accounts on delete cascade,
    spaces uuid[] not null
);
