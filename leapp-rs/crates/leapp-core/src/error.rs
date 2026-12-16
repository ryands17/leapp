use std::fmt;

use aws_sdk_sts::error::{DisplayErrorContext, ProvideErrorMetadata, SdkError};
use uuid::Uuid;

/// The input field that an `Error::InvalidInput` is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Name,
    AccessKeyId,
    SecretAccessKey,
    Profile,
    Region,
    MfaDevice,
    ParentSession,
    RoleArn,
    RoleSessionName,
    ExternalId,
    Alias,
    PortalUrl,
    PortalRegion,
    SessionRegion,
    SegmentName,
    VisibleColumns,
}

impl fmt::Display for Field {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Field::Name => "name",
            Field::AccessKeyId => "access_key_id",
            Field::SecretAccessKey => "secret_access_key",
            Field::Profile => "profile",
            Field::Region => "region",
            Field::MfaDevice => "mfa_device",
            Field::ParentSession => "parent_session",
            Field::RoleArn => "role_arn",
            Field::RoleSessionName => "role_session_name",
            Field::ExternalId => "external_id",
            Field::Alias => "alias",
            Field::PortalUrl => "portal_url",
            Field::PortalRegion => "portal_region",
            Field::SessionRegion => "session_region",
            Field::SegmentName => "segment_name",
            Field::VisibleColumns => "visible_columns",
        })
    }
}

#[derive(thiserror::Error, Debug)]
pub enum Error {
    #[error("session {0} not found")]
    NotFound(Uuid),
    #[error("session {0} has another type")]
    WrongSessionType(Uuid),
    #[error("the parent sessions of \"{0}\" make a loop")]
    ChainLoop(String),
    #[error("integration {0} not found")]
    IntegrationNotFound(Uuid),
    #[error("named profile {0} not found")]
    ProfileNotFound(Uuid),
    #[error("segment {0} not found")]
    SegmentNotFound(usize),
    #[error("invalid {field}: {message}")]
    InvalidInput { field: Field, message: String },
    #[error("{0}")]
    Aws(String),
    #[error("overwrite of profile \"{0}\" was declined")]
    ProfileOverwriteDeclined(String),
    #[error("{0}")]
    ProfilePending(String),
    #[error("profile section \"{0}\" is in the credentials file more than one time")]
    DuplicateProfileSection(String),
    #[error(
        "a saved copy of profile \"{0}\" is in the keychain item \"aws-profile-backup-{0}\" \
         (service leapp-rs) and differs from ~/.aws/credentials. Restore it to \
         ~/.aws/credentials or delete the keychain item, then try again."
    )]
    BackupConflict(String),
    #[error(
        "the saved copy of profile \"{0}\" is missing from the keychain item \
         \"aws-profile-backup-{0}\" (service leapp-rs). Leapp RS removed its own keys from the \
         profile, but could not put your keys back."
    )]
    BackupMissing(String),
    #[error("Missing Multi Factor Authentication code")]
    MfaCancelled,
    /// A refresh needs a login of this integration and never asks the user.
    #[error("AWS SSO login needed")]
    SsoLoginNeeded(Uuid),
    /// A refresh needs an MFA code and never asks the user.
    #[error("MFA code needed")]
    MfaNeeded,
    #[error("AWS SSO login cancelled")]
    SsoLoginCancelled,
    #[error("AWS SSO login timed out. Log in again.")]
    SsoLoginTimeout,
    /// Another change of the integration ran during a login, a sync, a delete of the integration
    /// or a "set region for all": a portal edit, a logout, or a sync that added or removed its
    /// sessions. The text holds no secrets.
    #[error("the integration changed while this action ran. Try again.")]
    IntegrationChanged,
    #[error("Leapp RS is closing, so the session did not start")]
    Closing,
    #[error("workspace file version {0} is newer than this app supports")]
    UnsupportedVersion(u32),
    #[error("secret store error: {0}")]
    Secret(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The message from AWS if there is one and it is not empty, else the full error chain. The STS,
/// SSO and SSO-OIDC crates share one `SdkError` type. The message and the chain hold no request
/// input, so no access token or key goes in the text.
pub(crate) fn aws_message<E>(error: &SdkError<E>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
{
    match error.message().map(str::trim) {
        Some(message) if !message.is_empty() => message.to_string(),
        _ => DisplayErrorContext(error).to_string(),
    }
}
