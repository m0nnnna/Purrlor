-- DMs someone has taken off their own list, until something newer than this message is written in them.
create table dm_away (
    space uuid not null,
    account uuid not null,
    n bigint not null,
    primary key (space, account),
    foreign key (space, account) references members on delete cascade
);

-- An invite for one person, who alone can use it.
alter table invites add person uuid references accounts on delete cascade;
create index invites_person on invites (person) where person is not null;
-- They hear of it like of anything else. The Space may be on another server, and isn't known here then.
alter table activity add invited uuid, add home text;
create unique index activity_invited on activity (account, invited) where invited is not null;
