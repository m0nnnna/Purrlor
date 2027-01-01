-- Messages someone wants to find again. Whether one may still be seen is asked when the list is.
create table saved (
    account uuid not null references accounts on delete cascade,
    message uuid not null,
    space uuid not null,
    channel uuid not null,
    at bigint not null,
    primary key (account, message)
);
