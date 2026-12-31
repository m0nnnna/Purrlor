-- How someone's page looks (CBOR), and whether it came from the old Purrlor and wasn't changed since.
alter table profiles add style bytea, add brought boolean not null default false;

-- Files of a page that only people with an account may see.
alter table profile_media add members boolean not null default false;

-- What people wrote on someone's page, where the page's owner is at home.
create table guestbook (
    id uuid primary key,
    account uuid not null references accounts on delete cascade,
    by uuid not null references accounts on delete cascade,
    text text not null,
    at bigint not null
);
create index guestbook_page on guestbook (account, at desc);
create index guestbook_by on guestbook (by);
