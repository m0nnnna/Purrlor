-- What a message said before it was edited, with when each was written.
create table message_versions (
    message uuid not null references messages on delete cascade,
    at bigint not null,
    text text not null,
    primary key (message, at)
);
alter table messages add edited_at bigint;
-- What an emote is for: `emote`, `sticker` or `both`.
alter table emotes add used text not null default 'emote';
