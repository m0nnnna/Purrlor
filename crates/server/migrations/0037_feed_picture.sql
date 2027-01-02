-- A picture of one's own behind the main feeds, that nobody else sees.
create table feed_pictures (
    account uuid primary key references accounts on delete cascade,
    hash text not null references media,
    -- How much of the app's own background lies over it, in percent.
    dim smallint not null
);
create index feed_pictures_hash on feed_pictures (hash);
