-- Importing again: what people did here since the last time, and what of it stays.

-- A short mark of each kind of thing the import brought, as it was right after. Null: an older import, which took none.
alter table old_imports add made jsonb;

-- Which came with the import. The blocks people made here stay when it is done again, and so do those of an older
-- import, since nobody noted which those were.
alter table blocks add brought boolean not null default false;

-- Whether the last import switched someone's page on for people who aren't signed in (null: not known), and whether
-- they have switched it off here since.
alter table old_people add page_on boolean, add page_off boolean not null default false;
