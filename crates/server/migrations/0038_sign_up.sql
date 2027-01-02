-- What one needs to make an account besides a name and a password, and the mail server that confirms addresses.
alter table settings
    add column sign_up_code text,
    add column sign_up_email boolean,
    add column mail_server text,
    add column mail_user text,
    -- Encrypted with the server's key.
    add column mail_password bytea,
    add column mail_from text;
-- Confirmed, and of one account only. Only the admins and its owner see it.
alter table accounts add column email text;
create unique index accounts_email on accounts (lower(email));
-- Whether they have seen the welcome guide. It is for who comes from now on.
alter table accounts add column welcomed boolean not null default false;
update accounts set welcomed = true;
