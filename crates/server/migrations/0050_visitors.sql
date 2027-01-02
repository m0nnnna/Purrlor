-- Whether this server looks at links at all, how many videos one may have, and how long one may be live. Nothing where nobody said anything.
alter table settings add previews boolean, add videos_most integer, add stream_hours integer;
-- An admin keeps someone's page from people who aren't signed in, whatever their own switch says. Their public posts stay:
-- `public_hidden` takes those too, and the page from everyone.
alter table accounts add page_shut boolean not null default false;
