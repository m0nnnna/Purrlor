-- DMs someone has taken off their own list, until something newer than this message is written in them.
create table dm_away (
    space uuid not null,
    account uuid not null,
    n bigint not null,
    primary key (space, account),
    foreign key (space, account) references members on delete cascade
);
