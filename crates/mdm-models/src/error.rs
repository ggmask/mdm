use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Structured error categories required by PRD Section 21.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    InvalidUrl,
    NetworkUnavailable,
    ConnectionTimeout,
    HttpNotFound,
    HttpForbidden,
    DiskFull,
    PermissionDenied,
    UnsupportedVideo,
    AuthenticationFailure,
    InvalidTorrent,
    EngineUnavailable,
    FileIntegrityFailure,
    SecurityViolation,
    InvalidStateTransition,
    DatabaseError,
    DuplicateConflict,
    Cancelled,
    Internal,
}

impl ErrorCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::InvalidUrl => "Invalid URL",
            Self::NetworkUnavailable => "Network Unavailable",
            Self::ConnectionTimeout => "Connection Timeout",
            Self::HttpNotFound => "HTTP 404 Not Found",
            Self::HttpForbidden => "Access Restricted (403)",
            Self::DiskFull => "Disk Full",
            Self::PermissionDenied => "Permission Denied",
            Self::UnsupportedVideo => "Unsupported Video Source",
            Self::AuthenticationFailure => "Authentication Failure",
            Self::InvalidTorrent => "Invalid Torrent",
            Self::EngineUnavailable => "Engine Unavailable",
            Self::FileIntegrityFailure => "File Integrity Failure",
            Self::SecurityViolation => "Security Restriction",
            Self::InvalidStateTransition => "Invalid Operation",
            Self::DatabaseError => "Database Error",
            Self::DuplicateConflict => "File Already Exists",
            Self::Cancelled => "Cancelled",
            Self::Internal => "Internal Error",
        }
    }
}

/// User-facing and diagnostic error payload stored on tasks and surfaced in UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{message}")]
pub struct StructuredError {
    pub category: ErrorCategory,
    pub message: String,
    pub technical_details: String,
    pub suggested_action: String,
    pub retryable: bool,
}

impl StructuredError {
    pub fn new(
        category: ErrorCategory,
        message: impl Into<String>,
        technical_details: impl Into<String>,
        suggested_action: impl Into<String>,
        retryable: bool,
    ) -> Self {
        Self {
            category,
            message: message.into(),
            technical_details: technical_details.into(),
            suggested_action: suggested_action.into(),
            retryable,
        }
    }

    pub fn invalid_url(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::InvalidUrl,
            "The provided download URL is invalid or uses an unsupported scheme.",
            details,
            "Check the URL format and ensure it uses HTTP, HTTPS, FTP, or a magnet link.",
            false,
        )
    }

    pub fn network_unavailable(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::NetworkUnavailable,
            "Network connection is unavailable or was interrupted.",
            details,
            "Check your internet connection and retry the download.",
            true,
        )
    }

    pub fn timeout(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::ConnectionTimeout,
            "The remote server took too long to respond.",
            details,
            "Retry the download or increase the network timeout in Settings.",
            true,
        )
    }

    pub fn http_status(status: u16, details: impl Into<String>) -> Self {
        match status {
            401 | 407 => Self::new(
                ErrorCategory::AuthenticationFailure,
                format!("Authentication is required (HTTP {status})."),
                details,
                "Update credentials, cookies, or authorization headers and retry.",
                false,
            ),
            403 => Self::new(
                ErrorCategory::HttpForbidden,
                "Access to this resource was denied by the server (HTTP 403).",
                details,
                "Check Referer, cookies, or authorization headers, or refresh an expired link.",
                false,
            ),
            404 | 410 => Self::new(
                ErrorCategory::HttpNotFound,
                format!("The requested file was not found on the server (HTTP {status})."),
                details,
                "Verify the link is still valid and obtain a fresh URL if needed.",
                false,
            ),
            429 | 500..=599 => Self::new(
                ErrorCategory::NetworkUnavailable,
                format!("Temporary server error (HTTP {status})."),
                details,
                "Retry the download later.",
                true,
            ),
            _ => Self::new(
                ErrorCategory::Internal,
                format!("Unexpected HTTP status {status}."),
                details,
                "Check the URL and server response details, then retry.",
                false,
            ),
        }
    }

    pub fn disk_full(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::DiskFull,
            "Not enough free disk space to continue downloading.",
            details,
            "Free up space on the destination drive or choose a different download folder, then resume.",
            false,
        )
    }

    pub fn permission_denied(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::PermissionDenied,
            "Cannot write to the destination path due to insufficient permissions.",
            details,
            "Choose a writable download directory such as your Downloads folder.",
            false,
        )
    }

    pub fn engine_unavailable(engine_name: &str, details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::EngineUnavailable,
            format!("Required engine '{engine_name}' is not installed or failed health check."),
            details,
            "Open Settings -> Components to install, locate, or repair the component.",
            false,
        )
    }

    pub fn integrity_failure(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::FileIntegrityFailure,
            "Downloaded file failed size or checksum verification.",
            details,
            "Retry the download to obtain an uncorrupted copy.",
            true,
        )
    }

    pub fn security_violation(details: impl Into<String>) -> Self {
        Self::new(
            ErrorCategory::SecurityViolation,
            "Blocked potentially unsafe URL, redirect, or file path.",
            details,
            "Ensure the source URL does not redirect to local/private network resources.",
            false,
        )
    }
}
