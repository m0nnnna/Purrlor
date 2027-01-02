-- From which number of the copy's log on, leaving takes back that they asked to be there. Until the home has said
-- yes that is never: what is heard meanwhile about their going is from before they asked.
alter table joins add since bigint not null default 0;
alter table joins alter since set default 9223372036854775807;

-- Where posts live that someone here wrote, liked or commented on elsewhere. The copy of one may be gone, or never
-- have come, and what they do to it still has to reach it.
create table posts_away (
    post uuid primary key,
    home text not null
);
