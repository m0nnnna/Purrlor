-- A page someone is building and hasn't shown yet: a `PageDraft` (CBOR) without its files.
create table page_drafts (
    account uuid primary key references accounts on delete cascade,
    draft bytea not null,
    at bigint not null
);

-- What a draft shows, to its owner alone.
create table draft_media (
    account uuid not null references accounts on delete cascade,
    hash text not null references media,
    primary key (account, hash)
);
create index draft_media_hash on draft_media (hash);

-- Where the old server's links to one thing on someone's page lead: `music/<album>/<track>`, `art/<album>/<piece>`,
-- `commissions/<kind>` and `video/<id>`.
create table old_links (
    account uuid not null references accounts on delete cascade,
    what text not null,
    leads text not null,
    primary key (account, what)
);
