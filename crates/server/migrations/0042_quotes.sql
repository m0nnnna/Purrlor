-- Posts that quote another, newest first: a search looks at the words of both.
create index posts_quotes on posts (n desc) where original is not null and not bare;
