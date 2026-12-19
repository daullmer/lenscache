#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod api;
mod assets;
mod auth;
mod automount;
mod db;
mod imports;
mod mounter;
mod reader;
mod server;
mod state;
#[cfg(test)]
mod tests;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let filter = match std::env::var("RUST_LOG") {
        Ok(filter) => tracing_subscriber::EnvFilter::try_new(filter)?,
        Err(std::env::VarError::NotPresent) => tracing_subscriber::EnvFilter::new("info"),
        Err(error) => return Err(error.into()),
    };
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_ansi(false)
        .with_timer(tracing_subscriber::fmt::time::SystemTime)
        .try_init()
        .map_err(std::io::Error::other)?;
    if std::env::args().nth(1).as_deref() == Some("mount-helper") {
        return mounter::run().map_err(Into::into);
    }
    server::run().await
}
