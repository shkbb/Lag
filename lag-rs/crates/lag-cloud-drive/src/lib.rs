//! Google Drive for Lag's cloud storage (docs/spec/cloud.md §9):
//! * `oauth`   sign-in with PKCE and a loopback redirect, token refresh and revoke;
//! * `tokens`  the signed-in accounts' tokens, kept in `vault` (DPAPI files / the desktop's keyring);
//! * `drive`   the Drive REST v3 provider behind `lag_cloud::provider::CloudProvider`;
//! * `folder`  a NAS share / network drive / synced folder as a cloud; `sidecar` notes for its file properties;
//! * `webdav`  Nextcloud, ownCloud, Synology, QNAP, TrueNAS... (any WebDAV server);
//! * `dropbox` Dropbox (app folder); `onedrive` OneDrive (app folder); `session` the OAuth session the token-based providers share;
//! * `http`    the small HTTP trait the provider talks through (scripted in tests);
//! * `NativeHttp` the real transport: `winhttp`, or `curl` on Linux;
//! * `os`      SHA-256, random bytes, free space, opening the browser (win.rs / linux.rs).
#[cfg(target_os = "linux")]
pub mod curl;
pub mod drive;
pub mod dropbox;
pub mod folder;
pub mod http;
pub mod oauth;
pub mod onedrive;
pub mod session;
pub mod sidecar;
pub mod tokens;
pub mod vault;
pub mod webdav;
#[cfg(windows)]
pub mod winhttp;

#[cfg_attr(windows, path = "win.rs")]
#[cfg_attr(target_os = "linux", path = "linux.rs")]
pub mod os;
#[cfg(test)]
mod transport_tests;

#[cfg(target_os = "linux")]
pub use curl::Curl as NativeHttp;
#[cfg(windows)]
pub use winhttp::WinHttp as NativeHttp;

pub use drive::GoogleDrive;
pub use oauth::{ClientConfig, SignInError, Tokens};
