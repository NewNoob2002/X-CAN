//! Error types shared across protocol codecs and transport backends.

use thiserror::Error;

/// Convenience result alias for `xcan-core`.
pub type Result<T> = std::result::Result<T, XcanError>;

/// Unified error type for X-CAN host operations.
#[derive(Debug, Error)]
pub enum XcanError {
    #[error("device not found: {0}")]
    NotFound(String),

    #[error("multiple devices found; specify serial number: {0}")]
    AmbiguousDevice(String),

    #[error("device disconnected during {operation}")]
    Disconnected { operation: String },

    #[error("USB transfer timed out during {operation}")]
    Timeout { operation: String },

    #[error("device rejected request with STALL during {operation}")]
    Stall { operation: String },

    #[error("insufficient USB permission during {operation}: {hint}")]
    Permission { operation: String, hint: String },

    #[error("device mode mismatch: expected {expected}, found {actual}")]
    WrongMode {
        expected: &'static str,
        actual: &'static str,
    },

    #[error("unsupported capability or feature: {0}")]
    Unsupported(String),

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("protocol error: {0}")]
    Protocol(String),

    #[error("boot firmware error (code {code}): {detail}")]
    BootError { code: u8, detail: &'static str },

    #[error("JCAN dropped {0} frame(s) it had accepted")]
    JcanTxDropped(usize),

    #[error("CAN channel is stopped")]
    CanStopped,

    #[error("CAN controller is bus-off")]
    BusOff,

    #[error("CAN transmission confirmation is unavailable on this channel")]
    TxConfirmationUnavailable,

    #[error("CAN adapter rejected the submitted frame")]
    TxRejected,

    #[error("timed out waiting for CAN transmission confirmation")]
    TxUnconfirmed,

    #[error("a previous CAN transmission is still unconfirmed; restart the channel to clear it")]
    TxUndrained,

    #[error("CAN session is busy")]
    SessionBusy,

    #[error("CAN session operation was cancelled")]
    SessionCancelled,

    #[error("could not stop CAN session: {0}")]
    SessionStop(String),

    #[error("multiple CAN sources found; specify a source: {0}")]
    AmbiguousSource(String),

    #[error("periodic CAN job not found")]
    JobNotFound,

    #[error("a CAN recording is already active or flushing")]
    RecordingActive,

    #[error("CAN recording failed: {0}")]
    Recording(#[source] std::io::Error),

    #[error("fault injection cancelled")]
    InjectionCancelled,

    #[error("failed to re-lock fault injection: {0}")]
    InjectionLock(Box<Self>),

    #[error("{task}; also failed to re-lock fault injection: {lock}")]
    InjectionAndLock { task: Box<Self>, lock: Box<Self> },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
