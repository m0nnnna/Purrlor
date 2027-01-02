-- Addresses at which something that isn't a person writes into a channel. Of the secret in one only its SHA-256 is kept.
create table webhooks (
    id uuid primary key,
    channel uuid not null references channels on delete cascade,
    name text not null,
    icon text references media,
    token bytea not null,
    made_by uuid references accounts on delete set null,
    at bigint not null
);
create index webhooks_channel on webhooks (channel);
create index webhooks_icon on webhooks (icon) where icon is not null;

-- What wrote a message, if no person did.
alter table messages add hook bytea;
