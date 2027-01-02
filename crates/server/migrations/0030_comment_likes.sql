-- Liking comments, and seeing who liked something, the latest first.
create table comment_likes (
    comment uuid not null references comments on delete cascade,
    account uuid not null references accounts on delete cascade,
    at bigint not null,
    primary key (comment, account)
);
create index comment_likes_account on comment_likes (account);
alter table comments add likes bigint not null default 0;
-- When those of before were made isn't known: they are the oldest.
alter table post_likes add at bigint not null default 0;
alter table post_likes alter column at set default (extract(epoch from clock_timestamp()) * 1000)::bigint;
