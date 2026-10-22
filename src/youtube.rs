//! Shared YouTube API client.
//!
//! One client is reused for every search/details request so HTTP connections,
//! client config and on-disk cache survive between calls. The cache lives in
//! the ytrs config directory instead of the current working directory.

use std::sync::LazyLock;

use rustypipe::client::RustyPipe;

use crate::config::ytrs_config_dir;

static CLIENT: LazyLock<Result<RustyPipe, String>> = LazyLock::new(|| {
    RustyPipe::builder()
        .storage_dir(ytrs_config_dir())
        .no_reporter()
        .build()
        .map_err(|e| format!("Failed to initialize YouTube client: {e:#}"))
});

pub fn client() -> Result<&'static RustyPipe, String> {
    CLIENT.as_ref().map_err(|e| e.clone())
}
