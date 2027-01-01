use std::{io::{IsTerminal, Read}, env, process::ExitCode, time::Duration};

use purrlor_server::{App, Ask, Config, Kept, RUNNING, admin, connection, import, relay, restored};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::{net::TcpListener, signal::unix::{SignalKind, signal}};

const HELP: &str = "purrlor-server                 run the server
purrlor-server status          how many people, Spaces, messages and files there are
purrlor-server audit [how many]
                               what the admins did, newest first
purrlor-server signups on|off  whether people can make an account themselves
purrlor-server signups code [new|off]
                               the code they need for it, a new one, or none
purrlor-server signups email on|off
                               whether they have to confirm an email address (the mail server is set in the app)
purrlor-server restored        run once after putting back a backup, before starting
purrlor-server import <people> [<kept>] [again]
                               bring over what the Matrix server before this one holds: docs/importing.md

People. --reason \"why\" after any of these goes in the audit log:
purrlor-server people                        everyone of this server
purrlor-server account <name> [admin]        make an account, with the password on standard input
purrlor-server admin <name> [off]            make an account an admin, or no longer one
purrlor-server email <name> [address]        change their email address, or take it out
purrlor-server password <name>               give them a new password and sign them out everywhere
purrlor-server second <name>                 remove their second steps and sign them out everywhere
purrlor-server deactivate <name>             close the account for good

Pages for people who aren't signed in:
purrlor-server pages                         who has theirs on, and who is hidden
purrlor-server pages hide <name>             hide someone, their public posts too
purrlor-server pages unhide <name>
Other servers:
purrlor-server peers                                list them, and say who this one is
purrlor-server peers add <address>                  ask a server who it is
purrlor-server peers add <address> <fingerprint>    approve it. Its admin has to approve this one too
purrlor-server peers everyone <server> on|off       share everyone's public posts with it, if its admin wants that too
purrlor-server peers remove <server>                have nothing to do with it any more, whatever a relay says

Relays, through which servers find each other by themselves:
purrlor-server relay                                the relays this server uses, and who uses this one
purrlor-server relay add <server>                   use one: its servers become peers here, and this one theirs
purrlor-server relay leave <server>                 stop using it. The peers it brought stay
purrlor-server relay none                           use none
purrlor-server relay on|ask|off                     be one for others: for all, for those let in by hand, or not
purrlor-server relay let <server>                   let one in that waits
purrlor-server relay ban <server>                   take one off the list, and away from everyone who has it from here
purrlor-server relay unban <server>";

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
            println!("{server} is removed, and no relay brings it back. Its people leave the Spaces here, and copies of its Spaces and posts are deleted, within seconds if the server runs.");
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
                let how = peer.relay.map_or("approved here".into(), |relay| format!("through the relay {relay}"));
                println!("{} at {}\n    {}\n    {how}; {heard}; {shares}", peer.domain, peer.origin, peer.fingerprint);
            }
        }
    }
    Ok(())
}

/// Finding other servers, and being where they find each other.
async fn relays(db: &sqlx::PgPool, args: &[&str]) -> Result<(), String> {
    let config = Config::from_env()?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    match *args {
        ["add", server] => {
            let trouble = relay::add(&config, db, server).await?;
            println!("This server finds others through {} from now on, and they find it.", relay::name(server)?);
            if let Some(why) = trouble {
                println!("But for now: {why}. It is asked again by itself.");
            }
        }
        ["leave", server] => {
            let server = relay::name(server)?;
            if relay::leave(db, Some(&server)).await.map_err(broken)? == 0 {
                return Err(format!("this server doesn't use {server} as a relay"));
            }
            println!("{server} isn't used any more. The peers it brought stay: `peers remove` ends one.");
        }
        ["none"] => {
            relay::leave(db, None).await.map_err(broken)?;
            println!("This server uses no relay. The peers it has stay: `peers remove` ends one.");
        }
        [how @ ("on" | "ask" | "off")] => {
            relay::open(db, how).await.map_err(broken)?;
            println!("{}", match how {
                "off" => "This server is no relay any more. The peers it has stay.".into(),
                _ => format!("This server is a relay. Others use it with\n\n    relay add {}\n\n{}", config.domain, if how == "ask" { "and wait until you let them in: `relay` lists them." } else { "and become peers of each other and of this one." }),
            });
        }
        [what @ ("let" | "ban" | "unban"), server] => {
            let server = relay::name(server)?;
            let state = match what { "let" => "listed", "ban" => "blocked", _ => "free" };
            if !relay::set(db, &server, state).await.map_err(broken)? {
                return Err(format!("{server} {}", match what { "let" => "doesn't wait to be let in", "ban" => "is banned already", _ => "isn't banned" }));
            }
            println!("{server} {}", match what {
                "let" => "is let in, and hears of the others within minutes.",
                "ban" => "is banned. Servers that have it from here part with it within minutes, unless their admins approved it.",
                _ => "isn't banned any more. It comes back once it asks again, within the hour.",
            });
        }
        _ => {
            let all = relay::overview(db).await.map_err(broken)?;
            if !all.chosen {
                println!("Nobody has chosen a relay for this server yet.");
            } else if all.used.is_empty() {
                println!("This server uses no relay.");
            }
            for (domain, heard, trouble) in all.used {
                let heard = heard.map_or("hasn't answered yet".into(), |minutes| format!("answered {minutes} minutes ago"));
                println!("uses {domain}: {heard}{}{trouble}", if trouble.is_empty() { "" } else { "; " });
            }
            println!("{}", match all.open.as_str() { "on" => "It is a relay for anyone.", "ask" => "It is a relay for those let in by hand.", _ => "It is no relay itself." });
            for (domain, state, quiet) in all.nodes {
                let state = match state.as_str() { "blocked" => "banned", "waiting" => "waits to be let in", _ => "listed" };
                println!("    {domain:<32}  {state}{}", quiet.map_or(String::new(), |hours| format!(", asked {hours} hours ago")));
            }
        }
    }
    Ok(())
}

/// Everything from the server before this one: whose names are in the file `people`, one in a line, and
/// what its token server kept in the folder `kept`.
async fn bring(db: sqlx::PgPool, args: &[&str]) -> Result<(), String> {
    let read = |path: &str| std::fs::read_to_string(path).map_err(|error| format!("{path}: {error}"));
    let need = |name: &str| env::var(name).ok().filter(|value| !value.is_empty()).ok_or(format!("{name} is not set"));
    let (again, files): (Vec<&str>, Vec<&str>) = args.iter().partition(|arg| **arg == "again");
    let [people, kept @ ..] = &files[..] else { return Err(HELP.into()) };
    let kept = match kept {
        [] => Kept::default(),
        [folder] => Kept::read(folder.as_ref())?,
        _ => return Err(HELP.into()),
    };
    let ask = Ask {
        old: need("PURRLOR_OLD_SERVER")?.parse().map_err(|error| format!("PURRLOR_OLD_SERVER is not an address: {error}"))?,
        token: need("PURRLOR_OLD_TOKEN")?,
        people: read(people)?.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect(),
        kept,
        again: !again.is_empty(),
    };
    let tally = import(Config::from_env()?, db, ask).await?;
    println!("{tally}");
    if tally.whole() { Ok(()) } else { Err("It is all stored, but the numbers don't add up. Don't switch over before it is known why.".into()) }
}

/// What people are and may do, from the command line.
async fn people(db: &sqlx::PgPool, args: &[&str], reason: &str) -> Result<(), String> {
    let config = Config::from_env()?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    match *args {
        ["admin", name, ref off @ ..] => {
            admin::mark_admin(&config, db, name, off.is_empty()).await?;
            println!("{name} is {} admin now.", if off.is_empty() { "an" } else { "no longer an" });
        }
        ["account", name, ref mark @ ..] => {
            let mut password = String::new();
            std::io::stdin().take(2000).read_to_string(&mut password).map_err(|error| error.to_string())?;
            let name = admin::create(&config, db, name, password.trim_end_matches(['\r', '\n']).to_owned(), !mark.is_empty()).await?;
            println!("The account {name} is made{}.", if mark.is_empty() { "" } else { ", and is an admin" });
        }
        ["password", name] => {
            let password = admin::password(&config, db, name, reason).await?;
            println!("{name} is signed out everywhere. Their new password, to hand on to them:\n\n    {password}");
        }
        ["second", name] => {
            admin::second(&config, db, name, reason).await?;
            println!("{name} has no second step any more, and is signed out everywhere. Their password still works.");
        }
        ["deactivate", name] => {
            let left = admin::deactivate(&config, db, name, reason).await?;
            println!("{name} is deactivated. {left}");
        }
        ["email", name, ref new @ ..] => {
            let new = new.first().copied().unwrap_or_default();
            admin::email(&config, db, name, new).await?;
            println!("{}", if new.is_empty() { format!("{name} has no email address any more.") } else { format!("The email address of {name} is {new}.") });
        }
        ["people"] => {
            for (name, is_admin, gone, made, email) in admin::people(db).await.map_err(broken)? {
                let what = if gone { "deactivated" } else if is_admin { "admin" } else { "" };
                println!("{name:<32}  since {made}  {what:<11}  {email}");
            }
        }
        ["pages", "hide" | "unhide", name] => {
            let hidden = args[1] == "hide";
            admin::hide(&config, db, name, hidden, reason).await?;
            println!("{name} is {}", if hidden { "hidden: neither their page nor their public posts are shown to people who aren't signed in." } else { "no longer hidden." });
        }
        _ => {
            let all = admin::pages(db).await.map_err(broken)?;
            if all.is_empty() {
                println!("Nobody's page is on, and nobody is hidden.");
            }
            for (name, on, hidden) in all {
                println!("{name:<32}  page {}{}", if on { "on" } else { "off" }, if hidden { ", hidden by an admin" } else { "" });
            }
        }
    }
    Ok(())
}

async fn run() -> Result<(), String> {
    let mut args: Vec<String> = env::args().skip(1).collect();
    // Why, for the audit log.
    let mut reason = String::new();
    if let Some(at) = args.iter().position(|arg| arg == "--reason")
        && at + 1 < args.len()
    {
        reason = args.drain(at..=at + 1).nth(1).unwrap_or_default().chars().filter(|letter| !letter.is_control()).take(500).collect();
    }
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let known = matches!(
        args[..],
        [] | ["restored"] | ["status"] | ["signups", "on" | "off"] | ["signups", "code"] | ["signups", "code", "new" | "off"] | ["signups", "email", "on" | "off"] | ["email", _] | ["email", _, _] | ["audit"] | ["audit", _] | ["import", _, ..]
            | ["people"] | ["people", "list"] | ["account", _] | ["account", _, "admin"] | ["admin", _] | ["admin", _, "off"]
            | ["password" | "second" | "deactivate", _] | ["pages"] | ["pages", "list"] | ["pages", "hide" | "unhide", _]
            | ["peers"] | ["peers", "add", _, ..] | ["peers", "everyone", _, "on" | "off"] | ["peers", "remove", _]
            | ["relay"] | ["relay", "none" | "on" | "ask" | "off"] | ["relay", "add" | "leave" | "let" | "ban" | "unban", _]
    );
    if !known {
        return Err(HELP.into());
    }
    let address = env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    // Only the running server says that it is one.
    let options: PgConnectOptions = connection(address.parse().map_err(broken)?);
    let options = if args.is_empty() { options.application_name(RUNNING) } else { options };
    let db = PgPoolOptions::new().max_connections(20).acquire_timeout(Duration::from_secs(10)).connect_with(options).await.map_err(broken)?;
    match args[..] {
        ["restored"] => {
            println!("{} logs start again. Every app gets a fresh copy when it connects.", restored(&db).await.map_err(broken)?);
            return Ok(());
        }
        ["status"] => {
            println!("{}", admin::status(&db).await.map_err(broken)?);
            return Ok(());
        }
        ["signups", "code", ref how @ ..] => {
            let code = match how {
                ["new"] => Some(admin::new_code(&db).await.map_err(broken)?),
                ["off"] => { admin::no_code(&db).await.map_err(broken)?; None }
                _ => admin::code(&db).await.map_err(broken)?,
            };
            match code {
                Some(code) => println!("To make an account people need the sign-up code\n\n    {code}"),
                None => println!("Nobody needs a code to make an account."),
            }
            return Ok(());
        }
        ["signups", "email", on] => {
            admin::sign_up_email(&db, on == "on").await?;
            println!("{}", if on == "on" { "To make an account people have to confirm an email address." } else { "Nobody has to confirm an email address to make an account." });
            return Ok(());
        }
        ["signups", on] => {
            admin::sign_ups(&db, on == "on").await.map_err(broken)?;
            println!("People {} make an account themselves now.", if on == "on" { "can" } else { "can't" });
            return Ok(());
        }
        ["audit", ref most @ ..] => {
            let most = most.first().map_or(Ok(50), |most| most.parse().map_err(|_| "how many is a number"))?;
            for (at, by, action, about, why) in admin::audit(&db, most).await.map_err(broken)? {
                println!("{at}  {by:<16}  {action} {about}{}{why}", if why.is_empty() { "" } else { ": " });
            }
            return Ok(());
        }
        ["import", ref rest @ ..] => return bring(db, rest).await,
        ["peers", ref rest @ ..] => return peers(&db, rest).await,
        ["relay", ref rest @ ..] => return relays(&db, rest).await,
        ["account" | "admin" | "email" | "password" | "second" | "deactivate" | "people" | "pages", ..] => {
            // `people list` is `people`.
            let args = if args == ["people", "list"] { &args[..1] } else { &args[..] };
            return people(&db, args, &reason).await;
        }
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
