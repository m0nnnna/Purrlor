-- What someone brought from the old server themselves: messages that server couldn't read either. Sealed by their
-- own keys, so it goes when those go.
create table old_messages (
    account uuid not null references account_keys on delete cascade,
    id uuid not null,
    sealed bytea not null,
    primary key (account, id)
);
create table old_message_files (
    account uuid not null,
    message uuid not null,
    hash text not null references media,
    primary key (account, message, hash),
    foreign key (account, message) references old_messages on delete cascade
);
create index old_message_files_hash on old_message_files (hash);
