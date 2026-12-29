use std::{env, process::ExitCode, time::Duration};

use purrlor_server::{App, Config, make_admin, restored};
use sqlx::postgres::PgPoolOptions;
use tokio::{net::TcpListener, signal::unix::{SignalKind, signal}};

const HELP: &str = "purrlor-server                 run the server
purrlor-server admin <name>    make an account an admin
purrlor-server restored        run once after putting back a backup, before starting";

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt().with_target(false).init();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if !matches!(args[..], [] | ["admin", _] | ["restored"]) {
        return Err(HELP.into());
    }
    let address = env::var("DATABASE_URL").map_err(|_| "DATABASE_URL is not set")?;
    let broken = |error: sqlx::Error| format!("the database: {error}");
    let db = PgPoolOptions::new().max_connections(20).acquire_timeout(Duration::from_secs(10)).connect(&address).await.map_err(broken)?;
    match args[..] {
        ["admin", name] => {
            if !make_admin(&db, name).await.map_err(broken)? {
                return Err(format!("nobody here is called {name}"));
            }
            println!("{name} is an admin now.");
            return Ok(());
        }
        ["restored"] => {
            println!("{} logs start again. Every app gets a fresh copy when it connects.", restored(&db).await.map_err(broken)?);
            return Ok(());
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
