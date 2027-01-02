-- What people chose others to see of them. Whoever isn't in here chose nothing.
create table statuses (
    account uuid primary key references accounts on delete cascade,
    state text not null,
    text text not null,
    typing text not null,
    receipts boolean not null
);
