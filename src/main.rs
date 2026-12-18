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
    if std::env::args().nth(1).as_deref() == Some("mount-helper") {
        return mounter::run().map_err(Into::into);
    }
    server::run().await
}
