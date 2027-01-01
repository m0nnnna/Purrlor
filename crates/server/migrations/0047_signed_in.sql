-- Posts for everyone with an account, and for nobody else.
alter table posts drop constraint posts_audience_check;
alter table posts add constraint posts_audience_check check (audience in ('public', 'signed_in', 'followers', 'space', 'only_me'));
-- What the feeds of everyone read.
drop index posts_public, posts_watch;
create index posts_public on posts (n desc) where audience in ('public', 'signed_in');
create index posts_watch on posts (n) where title is not null and audience in ('public', 'signed_in');
