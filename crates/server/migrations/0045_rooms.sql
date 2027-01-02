-- What someone in a call says about themself, for those who see who is in it.
alter table calls add muted boolean not null default false, add deaf boolean not null default false;
-- A channel's picture.
alter table channels add icon text references media;
create index channels_icon on channels (icon) where icon is not null;
-- Who has read the furthest in a channel, however many there are in its Space.
create index read_markers_furthest on read_markers (channel, n desc);
