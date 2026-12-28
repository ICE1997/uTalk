//! The one error every desktop command rejects with. The message is the text
//! the window shows, unchanged from the underlying error; the code lets the
//! window react without matching that text.
use serde::Serialize;
use std::fmt;

/// A closed set: add a code only when a command produces it and the window
/// has a reason to tell it apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// The app is locked; unlock first.
    Locked,
    /// The message, transfer or record no longer exists.
    NotFound,
    /// Not connected, or the contact is offline or being reconnected.
    Offline,
    /// The request itself was rejected: a bad value, name or option.
    Invalid,
    /// Something changed meanwhile (identity, route, settings); review and retry.
    Conflict,
    /// Refused for now: retry later, disconnect first, a queue is full or
    /// work is still pending.
    Busy,
    /// Reading or writing a local file or the database failed.
    Io,
    /// Anything else.
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: String,
}

pub type CommandResult<T> = Result<T, CommandError>;

impl CommandError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
    pub fn locked() -> Self {
        Self::new(ErrorCode::Locked, LOCKED)
    }
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Invalid, message)
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }
    pub fn busy(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Busy, message)
    }
    pub fn offline(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Offline, message)
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }
    pub fn io(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Io, message)
    }
    /// Text from a library error without a mapping of its own.
    pub fn text(e: impl fmt::Display) -> Self {
        Self::from(e.to_string())
    }
    /// Rewords the message and keeps the code.
    pub fn reword(self, f: impl FnOnce(&str) -> String) -> Self {
        Self::new(self.code, f(&self.message))
    }
}

pub const LOCKED: &str = "应用已锁定";

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for CommandError {}

/// Helpers that still build their message as text report `internal`; give
/// them a code with one of the constructors when the window needs one.
impl From<String> for CommandError {
    fn from(message: String) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}
impl From<&str> for CommandError {
    fn from(message: &str) -> Self {
        Self::new(ErrorCode::Internal, message)
    }
}
/// Lets text-returning helpers (and tests) call commands with `?`.
impl From<CommandError> for String {
    fn from(error: CommandError) -> Self {
        error.message
    }
}

impl From<std::io::Error> for CommandError {
    fn from(e: std::io::Error) -> Self {
        Self::io(e.to_string())
    }
}
impl From<tauri::Error> for CommandError {
    fn from(e: tauri::Error) -> Self {
        Self::from(e.to_string())
    }
}
impl From<tokio::task::JoinError> for CommandError {
    fn from(e: tokio::task::JoinError) -> Self {
        Self::from(e.to_string())
    }
}
impl From<serde_json::Error> for CommandError {
    fn from(e: serde_json::Error) -> Self {
        Self::from(e.to_string())
    }
}

impl From<utalk_storage::Error> for CommandError {
    fn from(e: utalk_storage::Error) -> Self {
        use utalk_storage::Error as E;
        let code = match &e {
            E::InvalidLimits
            | E::InvalidPhrase
            | E::InvalidReminder
            | E::InvalidProfile
            | E::InvalidDirectoryEntry
            | E::InvalidPending
            | E::Archive
            | E::ArchiveOtherInstall
            | E::ArchiveSize
            | E::ArchiveRow
            | E::SchemaTooNew(_)
            | E::Key => ErrorCode::Invalid,
            E::Missing | E::NoPeer => ErrorCode::NotFound,
            E::Relocation => ErrorCode::Conflict,
            E::PendingTexts | E::PendingGroup | E::Active => ErrorCode::Busy,
            E::ArchiveIo(_)
            | E::Backup(_)
            | E::Database(_)
            | E::Metadata(_)
            | E::File(_)
            | E::Encrypt(_) => ErrorCode::Io,
            _ => ErrorCode::Internal,
        };
        Self::new(code, e.to_string())
    }
}

impl From<utalk_core::Error> for CommandError {
    fn from(e: utalk_core::Error) -> Self {
        use utalk_core::Error as E;
        let code = match &e {
            E::Busy | E::Capacity | E::Full => ErrorCode::Busy,
            E::Identity => ErrorCode::Conflict,
            E::Room(_) | E::File | E::Folder(_) | E::Wire(_) | E::Address => ErrorCode::Invalid,
            E::Inactive => ErrorCode::NotFound,
            E::Io(_) => ErrorCode::Io,
            E::Closed | E::Offline => ErrorCode::Offline,
        };
        Self::new(code, e.to_string())
    }
}

impl From<utalk_service::Error> for CommandError {
    fn from(e: utalk_service::Error) -> Self {
        use utalk_service::Error as E;
        let code = match e {
            E::Transport(e) => return e.into(),
            E::Storage(e) => return e.into(),
            E::Io(e) => return e.into(),
            E::Packet(_) | E::Invalid(_) | E::RecallDenied | E::IncompleteRecipients => {
                ErrorCode::Invalid
            }
            E::Recalled | E::Unavailable => ErrorCode::NotFound,
            E::FileChanged | E::RouteChanged | E::Blocked | E::ClaimLost => ErrorCode::Conflict,
            E::Submitting => ErrorCode::Busy,
            E::Reconnecting | E::NetworkRecovering | E::Offline => ErrorCode::Offline,
            E::Inspect(_) => ErrorCode::Invalid,
        };
        Self::new(code, e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_a_stable_code_and_the_original_message() {
        let e = CommandError::from(utalk_storage::Error::Missing);
        assert_eq!(
            serde_json::to_value(&e).unwrap(),
            serde_json::json!({"code": "notFound", "message": "消息不存在或已删除"})
        );
        let e = CommandError::from(utalk_service::Error::Transport(utalk_core::Error::Closed));
        assert_eq!((e.code, e.message.as_str()), (ErrorCode::Offline, "未连接"));
        assert_eq!(String::from(CommandError::locked()), "应用已锁定");
    }
}
