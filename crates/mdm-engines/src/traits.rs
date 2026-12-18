use std::path::PathBuf;

use async_trait::async_trait;
use mdm_models::{
    DownloadId, DownloadSegment, DownloadState, DownloadTask, EngineMetadata, StructuredError,
};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct EngineCapabilities {
    pub supports_pause_resume: bool,
    pub supports_multi_connection: bool,
    pub supports_speed_limit: bool,
    pub supports_upload_limit: bool,
    pub supports_selective_files: bool,
}

#[derive(Debug, Clone)]
pub enum EngineUpdate {
    StateChanged {
        task_id: DownloadId,
        state: DownloadState,
    },
    Progress {
        task_id: DownloadId,
        downloaded_size: u64,
        total_size: Option<u64>,
        speed_bps: u64,
        upload_speed_bps: u64,
        uploaded_size: u64,
        eta_seconds: Option<u64>,
        connections: u16,
    },
    SegmentsUpdated {
        task_id: DownloadId,
        segments: Vec<DownloadSegment>,
    },
    MetadataUpdated {
        task_id: DownloadId,
        name: Option<String>,
        file_path: Option<PathBuf>,
        metadata: Box<EngineMetadata>,
    },
    Completed {
        task_id: DownloadId,
        final_path: PathBuf,
        total_size: u64,
        checksum_verified: Option<bool>,
    },
    Failed {
        task_id: DownloadId,
        error: StructuredError,
    },
    Cancelled {
        task_id: DownloadId,
    },
    LogEvent {
        task_id: DownloadId,
        event_type: String,
        message: String,
    },
}

pub type EngineUpdateTx = mpsc::UnboundedSender<EngineUpdate>;

/// Unified download engine abstraction matching PRD Section 3.3.
#[async_trait]
pub trait DownloadEngine: Send + Sync {
    fn capabilities(&self) -> EngineCapabilities;

    async fn start(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError>;

    async fn pause(&self, id: &str) -> Result<(), StructuredError>;

    async fn resume(&self, task: DownloadTask, tx: EngineUpdateTx) -> Result<(), StructuredError>;

    async fn cancel(&self, id: &str) -> Result<(), StructuredError>;

    async fn status(&self, id: &str) -> Result<DownloadState, StructuredError>;
}
