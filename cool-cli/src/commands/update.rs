//! `cool update` — self-update via axoupdater.
//!
//! Reads the install-receipt written by cargo-dist's shell/powershell
//! installer (`$LOCAL_DATA/ntucool/install-receipt.json` on Linux/macOS,
//! `%LOCALAPPDATA%\ntucool\install-receipt.json` on Windows), fetches the
//! latest GitHub release, and runs the installer in-place. The receipt key
//! is the cargo *package* name (`ntucool`), not the binary name (`cool`).
//!
//! Limitations:
//! - `cargo install ntucool` installs never have a receipt — surface a clear
//!   error pointing the user back to the installer script.
//! - macOS prebuilt is currently disabled in `dist-workspace.toml`, so even
//!   when the receipt exists, `run()` will fail to find a matching asset.

use anyhow::{Context, Result};
use axoupdater::AxoUpdater;

pub async fn run() -> Result<()> {
    let mut updater = AxoUpdater::new_for("ntucool");

    updater.load_receipt().context(
        "No install-receipt found — `cool update` only works for binaries \
         installed via the official installer script. To upgrade:\n  \
         - Installed via installer: re-run the installer once to bring this \
           binary up to a version that wrote a receipt, then `cool update` \
           will work on the next bump.\n  \
         - Installed via `cargo install`: run `cargo install ntucool --force`.\n  \
         - Fresh install: \n      curl --proto '=https' --tlsv1.2 -LsSf \
         https://github.com/kc0506/ntucool/releases/latest/download/ntucool-installer.sh | sh",
    )?;

    match updater.run().await? {
        Some(result) => {
            let from = result
                .old_version
                .as_ref()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "unknown".to_string());
            println!(
                "Updated cool: {from} → {} (tag {})",
                result.new_version, result.new_version_tag
            );
        }
        None => {
            println!("cool is already on the latest version.");
        }
    }
    Ok(())
}
