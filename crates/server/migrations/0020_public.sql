-- Pages for people who aren't signed in (docs/protocol.md, "Signed out"), and what an admin does from the
-- server's command line.

-- `public_page` is their own switch. `public_hidden` is an admin's, and wins over it: it hides their public posts
-- from people who aren't signed in too. `gone` is when an admin deactivated them.
alter table accounts add public_page boolean not null default false, add public_hidden boolean not null default false, add gone bigint;

-- What is done from the command line has nobody to name.
alter table server_audit alter by drop not null, add reason text not null default '';

-- What the command line wants done by the running server, which has the connections and the logs. `secret` is a
-- password's hash, never the password.
create table orders (
    id bigint generated always as identity primary key,
    what text not null,
    account uuid not null references accounts,
    secret text not null default '',
    reason text not null default '',
    taken boolean not null default false,
    done boolean not null default false,
    failed text,
    -- Of a deactivated account: Spaces it couldn't leave.
    said text not null default ''
);

-- How many are connected, for `status`: only the running server knows.
alter table settings add connected integer not null default 0;
