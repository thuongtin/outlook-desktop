use outlook_core::ProtocolKind;

pub const DEFAULT_AUTHORIZE_URL: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
pub const DEFAULT_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
pub const DEFAULT_DEVICE_CODE_URL: &str =
    "https://login.microsoftonline.com/common/oauth2/v2.0/devicecode";

pub const OUTLOOK_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:162.0) Gecko/20100101 Thunderbird/162.0";

/// Thunderbird `GRAPH_SCOPES` from `mailnews/base/src/OAuth2Providers.sys.mjs`.
pub const GRAPH_SCOPES: &str = concat!(
    "https://graph.microsoft.com/User.Read ",
    "https://graph.microsoft.com/MailboxFolder.ReadWrite ",
    "https://graph.microsoft.com/Mail.ReadWrite ",
    "https://graph.microsoft.com/Mail.Send ",
    "offline_access"
);

/// Thunderbird `MICROSOFT_SCOPES` from `mailnews/base/src/OAuth2Providers.sys.mjs`.
pub const IMAP_SCOPES: &str = concat!(
    "https://outlook.office.com/IMAP.AccessAsUser.All ",
    "https://outlook.office.com/POP.AccessAsUser.All ",
    "https://outlook.office.com/SMTP.Send ",
    "offline_access"
);

#[derive(Debug, Clone)]
pub struct OAuthEndpoints {
    pub authorize_url: String,
    pub token_url: String,
    pub device_code_url: String,
}

impl Default for OAuthEndpoints {
    fn default() -> Self {
        Self {
            authorize_url: DEFAULT_AUTHORIZE_URL.to_owned(),
            token_url: DEFAULT_TOKEN_URL.to_owned(),
            device_code_url: DEFAULT_DEVICE_CODE_URL.to_owned(),
        }
    }
}

pub fn scopes_for_protocol(protocol: ProtocolKind) -> &'static str {
    match protocol {
        ProtocolKind::Imap => IMAP_SCOPES,
        ProtocolKind::Graph | ProtocolKind::Auto => GRAPH_SCOPES,
    }
}
