use std::{io::IsTerminal, env, process::ExitCode, time::Duration};

use purrlor_server::{App, Ask, Config, RUNNING, import, make_admin, restored};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::{net::TcpListener, signal::unix::{SignalKind, signal}};

const HELP: &str = "purrlor-server                 run the server
purrlor-server admin <name> [off]
                               make an account an admin, or no longer one
purrlor-server restored        run once after putting back a backup, before starting
purrlor-server import <people> [<views>] [again]
                               bring over what the Matrix server before this one holds: docs/importing.md

Other servers:
purrlor-server peers                                list them, and say who this one is
purrlor-server peers add <address>                  ask a server who it is
purrlor-server peers add <address> <fingerprint>    approve it. Its admin has to approve this one too
purrlor-server peers everyone <server> on|off       share everyone's public posts with it, if its admin wants that too
purrlor-server peers remove <server>                have nothing to do with it any more";

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().with_target(false).with_writer(std::io::stderr).with_ansi(std::io::stderr().is_terminal()).init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// Knowing other servers. The running server looks at what this changes within seconds.
async fn peers(db: &sqlx::PgPool, args: &[&str]) -> Result<(), String> {
    let config = Config::from_env()?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    match *args {
        ["add", address, ref said @ ..] => {
            let about = purrlor_server::ask_about(&config, address).await?;
            let print = purrlor_server::fingerprint_of(&about);
            let said = said.concat().replace(' ', "");
            if said.is_empty() {
                println!("{} says that its key is\n\n    {print}\n\nAsk its admin whether that is so, not over that server itself. They see it with `peers`.\nIf it is, approve it:\n\n    peers add {address} {}", about.server, print.replace(' ', ""));
                return Ok(());
            }
            if said != print.replace(' ', "") {
                return Err(format!("that isn't the key of {}, which is {print}. Somebody may be in between.", about.server));
            }
            purrlor_server::add_peer(&config, db, &about).await?;
            println!("{} is approved. Its admin has to approve {} too:\n\n    peers add {} {}", about.server, config.domain, purrlor_server::own_peer(&config).origin, purrlor_server::own_peer(&config).fingerprint.replace(' ', ""));
        }
        ["everyone", server, wants] => {
            if !purrlor_server::share_with_peer(db, server, wants == "on").await.map_err(broken)? {
                return Err(format!("{server} isn't approved here"));
            }
            println!("Public posts of everyone are {} with {server}{}.", if wants == "on" { "shared" } else { "not shared any more" }, if wants == "on" { ", once its admin wants that too" } else { "" });
        }
        ["remove", server] => {
            if !purrlor_server::remove_peer(db, server).await.map_err(broken)? {
                return Err(format!("{server} isn't approved here"));
            }
            println!("{server} is removed. Its people leave the Spaces here, and copies of its Spaces and posts are deleted, within seconds if the server runs.");
        }
        _ => {
            let own = purrlor_server::own_peer(&config);
            println!("This is {} at {}, with the key\n\n    {}\n", own.domain, own.origin, own.fingerprint);
            let all = purrlor_server::peers(db).await.map_err(broken)?;
            if all.is_empty() {
                println!("It knows no other servers.");
            }
            for peer in all {
                let heard = peer.quiet.map_or("never heard of".into(), |hours| match hours {
                    0 => "heard of within the last hour".into(),
                    hours => format!("last heard of {hours} hours ago"),
                });
                let shares = match (peer.everyone, peer.theirs) {
                    (true, true) => "everyone's public posts are shared",
                    (true, false) => "its admin doesn't want to share everyone's public posts yet",
                    (false, true) => "its admin wants to share everyone's public posts",
                    (false, false) => "only posts of people someone follows are shared",
                };
                println!("{} at {}\n    {}\n    {heard}; {shares}", peer.domain, peer.origin, peer.fingerprint);
            }
        }
    }
    Ok(())
}

/// Everything from the server before this one: whose names are in the file `people`, one in a line, and how often
/// videos were watched in the file its token server kept that in.
async fn bring(db: sqlx::PgPool, args: &[&str]) -> Result<(), String> {
    let read = |path: &str| std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let need = |name: &str| env::var(name).ok().filter(|value| !value.is_empty()).ok_or(format!("{name} is not set"));
    let (again, files): (Vec<&str>, Vec<&str>) = args.iter().partition(|arg| **arg == "again");
    let [people, views @ ..] = &files[..] else { return Err(HELP.into()) };
    let views = match views {
        [] => Default::default(),
        [views] => {
            let kept: serde_json::Value = serde_json::from_str(&read(views)?).map_err(|error| format!("{views}: {error}"))?;
            kept["views"].as_object().into_iter().flatten().filter_map(|(video, count)| Some((video.clone(), count.as_i64()?))).collect()
        }
        _ => return Err(HELP.into()),
    };
    let ask = Ask {
        old: need("PURRLOR_OLD_SERVER")?.parse().map_err(|error| format!("PURRLOR_OLD_SERVER is not an address: {error}"))?,
        token: need("PURRLOR_OLD_TOKEN")?,
        people: read(people)?.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect(),
        views,
        again: !again.is_empty(),
    };
    let tally = import(Config::from_env()?, db, ask).await?;
    println!("{tally}");
    if tally.whole() { Ok(()) } else { Err("It is all stored, but the numbers don't add up. Don't switch over before it is known why.".into()) }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(args[..], [] | ["admin", _] | ["admin", _, "off"] | ["restored"] | ["import", _, ..] | ["peers"] | ["peers", "add", _, ..] | ["peers", "everyone", _, "on" | "off"] | ["peers", "remove", _]) {
        return Err(HELP.into());
    }
    let address = env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    // Only the running server says that it is one.
    let options: PgConnectOptions = address.parse().map_err(broken)?;
    let options = if args.is_empty() { options.application_name(RUNNING) } else { options };
    let db = PgPoolOptions::new().max_connections(20).acquire_timeout(Duration::from_secs(10)).connect_with(options).await.map_err(broken)?;
    match args[..] {
        ["admin", name, ref off @ ..] => {
            let on = off.is_empty();
            // With the name of this server or without. Someone of another one can't be an admin here.
            let own = format!(":{}", Config::from_env()?.domain);
            if !make_admin(&db, name.strip_suffix(&own).unwrap_or(name), on).await.map_err(broken)? {
                return Err(format!("nobody here is called {name}"));
            }
            if on {
                println!("{name} is an admin now.");
            } else {
                println!("{name} is no longer an admin. If they are connected now, that ends within an hour, or when the server starts again.");
            }
            return Ok(());
        }
        ["restored"] => {
            println!("{} logs start again. Every app gets a fresh copy when it connects.", restored(&db).await.map_err(broken)?);
            return Ok(());
        }
        ["import", ref rest @ ..] => return bring(db, rest).await,
        ["peers", ref rest @ ..] => return peers(&db, rest).await,
        _ => {}
    }

    let app = App::new(Config::from_env()?, db).await?;
    let listen = env::var("PURRLOR_LISTEN").unwrap_or("127.0.0.1:8080".into());
    let listener = TcpListener::bind(&listen).await.map_err(|error| format!("{listen}: {error}"))?;
    tracing::info!("listening on {listen}");

    let tidy = app.clone();
    tokio::spawn(async move {
        let mut hour = tokio::time::interval(Duration::from_secs(60 * 60));
        loop {
            hour.tick().await;
            if let Err(error) = tidy.tidy().await {
                tracing::error!("tidying up: {error}");
            }
        }
    });

    let mut asked = signal(SignalKind::terminate()).map_err(|error| error.to_string())?;
    let stop = async move {
        tokio::select! {
            _ = asked.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        tracing::info!("closing");
    };
    app.serve(listener, stop).await.map_err(|error| error.to_string())
}
