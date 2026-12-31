#![forbid(unsafe_code)]

//! AeroCast Out-of-Process Extension Runtime & `@raycast/api` / `@aerocast/api` Compatibility Host.
//!
//! Provides:
//! - Safe, bounded, zero-execution extension discovery (`discovery`)
//! - RFC 7636 OAuth 2.0 PKCE + pure-Rust RFC 6234 SHA-256 + loopback callback listener (`oauth`)
//! - Content-pinned workers: Linux Bubblewrap for Node, or explicit full-user trust.
//!   Broker capability checks apply in both modes; they do not confine native APIs.

pub mod approval;
pub mod discovery;
pub mod host;
mod isolation;
pub mod oauth;

pub use discovery::{
    DiscoveredExtension, DiscoveryError, ExtensionFormat, MAX_DISCOVERED_EXTENSIONS,
    discover_extensions, resolve_command_entrypoint,
};
pub use host::{
    AppInfo, ConfirmAlertRequest, ExtensionEvent, ExtensionHost, ExtensionHostConfig, HostBridge,
    HostError, LaunchCommandRequest, MAX_RPC_LINE, NodeCompatRuntimeHost, RuntimePaths,
    StdioRuntimeHost,
};
pub use oauth::{
    DEFAULT_OAUTH_TIMEOUT, LoopbackOAuthServer, OAuthCallbackResult, OAuthError, PkceChallenge,
    base64url_encode, compute_s256_challenge, generate_pkce, load_tokens, oauth_token_storage_key,
    parse_callback_url, remove_tokens, sha256, store_tokens,
};
