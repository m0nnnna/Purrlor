-- The number of the last event about the Space's roles or channels, so nobody has to look for it.
alter table logs add shaped bigint not null default 0;

alter table spaces add description text not null default '', add public boolean not null default false;

create table roles (
    -- Member, which everyone holds, has the Space's own ID.
    id uuid primary key,
    space uuid not null references spaces on delete cascade,
    name text not null,
    color text not null,
    position bigint not null,
    can text[] not null
);
create index roles_space on roles (space);
insert into roles select id, id, 'Member', '', 0, array['channel.see', 'message.send', 'message.react', 'message.files',
    'voice.join', 'voice.speak', 'voice.video', 'voice.screen', 'invite.create'] from spaces;

-- The number of the last event about this member.
alter table members add changed bigint not null default 0;

create table member_roles (
    space uuid not null,
    account uuid not null,
    role uuid not null references roles on delete cascade,
    primary key (space, account, role),
    foreign key (space, account) references members on delete cascade
);
create index member_roles_role on member_roles (role);

-- Apart from members, so that leaving and coming back doesn't end one.
create table timeouts (
    space uuid not null references spaces on delete cascade,
    account uuid not null references accounts on delete cascade,
    until bigint not null,
    primary key (space, account)
);

alter table channels
    alter position type bigint,
    add kind text not null default 'text' check (kind in ('text', 'voice', 'category')),
    add parent uuid references channels on delete set null,
    add topic text not null default '',
    add slowmode integer not null default 0;
create index channels_parent on channels (parent) where parent is not null;

create table channel_rules (
    channel uuid not null references channels on delete cascade,
    role uuid not null references roles on delete cascade,
    allow text[] not null,
    deny text[] not null,
    primary key (channel, role)
);
create index channel_rules_role on channel_rules (role);

create table bans (
    space uuid not null references spaces on delete cascade,
    account uuid not null references accounts on delete cascade,
    by text not null,
    reason text not null,
    at bigint not null,
    primary key (space, account)
);

create table invites (
    id uuid primary key,
    space uuid not null references spaces on delete cascade,
    account uuid not null references accounts on delete cascade,
    used bigint not null default 0,
    uses bigint,
    until bigint
);
create index invites_space on invites (space);

create table space_audit (
    id bigint generated always as identity primary key,
    space uuid not null references spaces on delete cascade,
    at bigint not null,
    by text not null,
    action text not null,
    about text not null,
    detail text not null
);
create index space_audit_space on space_audit (space, id);

-- For slowmode: when someone last wrote in a channel.
create index messages_by on messages (channel, by, at);
