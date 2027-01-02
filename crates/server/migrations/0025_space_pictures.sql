-- A Space's own picture.
alter table spaces add icon text references media;
create index spaces_icon on spaces (icon) where icon is not null;
