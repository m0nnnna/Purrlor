-- Reports to the admins that the import brought. They belong to no Space, so nothing else says where they are from.
alter table reports add brought boolean not null default false;
