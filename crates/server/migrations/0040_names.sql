-- What someone calls one of their devices, in place of what its app says it is.
alter table sessions add name text not null default '';
