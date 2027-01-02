-- What an admin sets in the app, while the server runs. Where there is nothing, the server's own settings count.
alter table settings
    add sign_up boolean,
    add upload_mb integer check (upload_mb between 1 and 4096),
    add video_mb integer check (video_mb between 1 and 4096),
    add calls boolean,
    add streams boolean,
    -- What people put into OBS.
    add stream_address text,
    add stream_kbps integer check (stream_kbps between 500 and 100000),
    add streams_most integer check (streams_most between 1 and 100),
    add uplink_mbps integer check (uplink_mbps between 1 and 100000),
    add replay_hours integer check (replay_hours between 0 and 8760),
    add replays_gb integer check (replays_gb between 0 and 100000);
