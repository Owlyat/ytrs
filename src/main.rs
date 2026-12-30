mod ai;
mod ai_playlist;
mod app;
mod artwork;
mod bootstrap;
mod cli;
mod config;
mod download;
mod input;
mod media;
mod mpv;
mod player;
mod playlist;
mod search;
mod sidebar;
mod spectrum;
mod transcript;
mod ui;
mod utility;
mod youtube;

use anyhow::Result;
use clap::Parser;
use tracing::{debug, info};

#[tokio::main]
async fn main() -> Result<()> {
    let _guard = bootstrap::init_tracing();
    info!("ytrs starting");
    let args = cli::Cli::parse();
    debug!(?args, "parsed CLI args");
    if args.ai_setup {
        info!("running AI setup");
        ai::setup().await?;
        return Ok(());
    }
    if matches!(args.command, Some(cli::AppActionCli::Update)) {
        info!("updating yt-dlp");
        download::update_yt_dlp(&args).await?;
        return Ok(());
    }
    if let Some(mut app) = bootstrap::build_app_from_cli(&args) {
        info!("running from CLI subcommand");
        app.run().await?;
        return Ok(());
    }
    info!("no subcommand, entering interactive mode");
    bootstrap::run_interactive(args).await
}
