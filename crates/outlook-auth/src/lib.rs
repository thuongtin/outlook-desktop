pub mod config;
pub mod device_code;
pub mod error;
pub mod pkce;
pub mod refresh;

pub use config::{
    GRAPH_SCOPES, IMAP_SCOPES, OAuthEndpoints, OUTLOOK_USER_AGENT, scopes_for_protocol,
};
pub use device_code::{
    DeviceCodeChallenge, DevicePollOutcome, poll_device_code_once, poll_device_code_until_complete,
    start_device_code,
};
pub use error::{AuthError, classify_oauth_error, detect_protocol_from_token, extract_jwt_emails};
pub use pkce::{LoopbackLoginSession, PkcePair, generate_pkce_pair};
pub use refresh::{TokenBundle, TokenManager, ValidAccessToken};
