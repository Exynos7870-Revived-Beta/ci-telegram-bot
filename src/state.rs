use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackedWorkflow {
    pub workflow_id: String,
    pub branch: String,
    pub workflow_name: String,
    pub pipeline_number: u64,
    pub chat_id: i64,
    pub message_id: i64,
    pub last_status: String,
    pub last_summary: String,
    pub show_downloads: bool,
    pub release_url: Option<String>,
    pub release_tag: Option<String>,
    #[serde(default)]
    pub commit_line: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct BotState {
    pub seen_workflows: HashSet<String>,
    pub tracked: HashMap<String, TrackedWorkflow>,
    pub tg_offset: i64,
}

impl BotState {
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(data) => serde_json::from_str(&data).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(tmp, path);
            }
        }
    }
}
