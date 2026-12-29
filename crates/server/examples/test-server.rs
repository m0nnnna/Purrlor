//! The server for the screen stories: the real one, except that embeds can reach one test page on this machine,
//! as `http://cats.test/`. `PURRLOR_TEST_SITE` says where that page is served. Not part of any release.
use purrlor_server::{App, Config};
use sqlx::postgres::PgPoolOptions;
use tokio::net::TcpListener;

#[tokio::main]
async fn main() -> Result<(), String> {
    tracing_subscriber::fmt().with_target(false).init();
    let need = |name: &str| std::env::var(name).map_err(|_| format!("{name} is not set"));
    let db = PgPoolOptions::new().max_connections(20).connect(&need("DATABASE_URL")?).await.map_err(|error| error.to_string())?;
    let app = App::new(Config::from_env()?, db).await?;
    let site = need("PURRLOR_TEST_SITE")?.parse().map_err(|error| format!("PURRLOR_TEST_SITE: {error}"))?;
    app.add_test_site("cats.test", site);
    let listener = TcpListener::bind(need("PURRLOR_LISTEN")?).await.map_err(|error| error.to_string())?;
    app.serve(listener, std::future::pending()).await.map_err(|error| error.to_string())
}
