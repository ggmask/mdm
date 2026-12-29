use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DailyStat {
    /// Local or UTC date formatted `YYYY-MM-DD`.
    pub day: String,
    pub bytes: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostStat {
    pub host: String,
    pub bytes: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CategoryStat {
    pub category: String,
    pub bytes: u64,
    pub count: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DownloadStatistics {
    pub total_bytes: u64,
    pub total_count: u64,
    pub daily: Vec<DailyStat>,
    pub top_hosts: Vec<HostStat>,
    pub by_category: Vec<CategoryStat>,
}
