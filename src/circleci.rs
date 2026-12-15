use reqwest::Client;
use serde::Deserialize;

#[derive(Debug, Clone)]
pub struct CircleClient {
    http: Client,
    token: String,
    project_slug: String,
}

#[derive(Debug, Deserialize)]
pub struct ItemsResponse<T> {
    pub items: Vec<T>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VcsCommit {
    pub subject: Option<String>,
    pub body: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VcsInfo {
    pub revision: Option<String>,
    pub branch: Option<String>,
    pub commit: Option<VcsCommit>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pipeline {
    pub id: String,
    pub number: u64,
    pub state: String,
    pub created_at: String,
    pub vcs: Option<VcsInfo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Workflow {
    pub id: String,
    pub name: String,
    pub status: String,
    pub created_at: String,
    pub stopped_at: Option<String>,
    pub pipeline_number: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Job {
    pub id: String,
    pub name: String,
    pub status: String,
    pub job_number: Option<u64>,
    pub started_at: Option<String>,
    pub stopped_at: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RerunResponse {
    pub workflow_id: String,
}

#[derive(Debug, Deserialize)]
pub struct TriggerResponse {
    pub id: String,
    pub number: u64,
}

#[derive(Debug, Deserialize)]
struct V1Job {
    steps: Option<Vec<V1Step>>,
}

#[derive(Debug, Deserialize)]
struct V1Step {
    name: String,
    actions: Vec<V1Action>,
}

#[derive(Debug, Deserialize)]
struct V1Action {
    status: Option<String>,
    output_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct V1LogChunk {
    message: String,
}

impl CircleClient {
    pub fn new(token: String, project_slug: String) -> Self {
        Self {
            http: Client::new(),
            token,
            project_slug,
        }
    }

    pub async fn latest_pipeline(&self, branch: &str) -> Result<Option<Pipeline>, reqwest::Error> {
        let url = format!(
            "https://circleci.com/api/v2/project/{}/pipeline?branch={}",
            self.project_slug, branch
        );
        let resp: ItemsResponse<Pipeline> = self
            .http
            .get(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.items.into_iter().next())
    }

    pub async fn trigger_pipeline(&self, branch: &str) -> Result<TriggerResponse, reqwest::Error> {
        let url = format!(
            "https://circleci.com/api/v2/project/{}/pipeline",
            self.project_slug
        );
        self.http
            .post(&url)
            .header("Circle-Token", &self.token)
            .json(&serde_json::json!({ "branch": branch }))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    pub async fn pipeline_workflows(&self, pipeline_id: &str) -> Result<Vec<Workflow>, reqwest::Error> {
        let url = format!("https://circleci.com/api/v2/pipeline/{}/workflow", pipeline_id);
        let resp: ItemsResponse<Workflow> = self
            .http
            .get(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.items)
    }

    pub async fn workflow(&self, workflow_id: &str) -> Result<Workflow, reqwest::Error> {
        let url = format!("https://circleci.com/api/v2/workflow/{}", workflow_id);
        self.http
            .get(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    pub async fn workflow_jobs(&self, workflow_id: &str) -> Result<Vec<Job>, reqwest::Error> {
        let url = format!("https://circleci.com/api/v2/workflow/{}/job", workflow_id);
        let resp: ItemsResponse<Job> = self
            .http
            .get(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.items)
    }

    pub async fn rerun_from_failed(&self, workflow_id: &str) -> Result<String, reqwest::Error> {
        let url = format!("https://circleci.com/api/v2/workflow/{}/rerun", workflow_id);
        let resp: RerunResponse = self
            .http
            .post(&url)
            .header("Circle-Token", &self.token)
            .json(&serde_json::json!({ "from_failed": true }))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.workflow_id)
    }

    pub async fn cancel_workflow(&self, workflow_id: &str) -> Result<(), reqwest::Error> {
        let url = format!("https://circleci.com/api/v2/workflow/{}/cancel", workflow_id);
        self.http
            .post(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn failed_job_log_tail(&self, job_number: u64, max_chars: usize) -> Result<String, reqwest::Error> {
        let url = format!(
            "https://circleci.com/api/v1.1/project/{}/{}",
            self.project_slug, job_number
        );
        let job: V1Job = self
            .http
            .get(&url)
            .header("Circle-Token", &self.token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;

        for step in job.steps.unwrap_or_default() {
            for act in step.actions {
                if act.status.as_deref() == Some("failed") {
                    if let Some(out_url) = act.output_url {
                        let chunks: Vec<V1LogChunk> = self
                            .http
                            .get(&out_url)
                            .send()
                            .await?
                            .error_for_status()?
                            .json()
                            .await?;
                        let full: String = chunks.into_iter().map(|c| c.message).collect();
                        let tail = if full.len() > max_chars {
                            &full[full.len() - max_chars..]
                        } else {
                            full.as_str()
                        };
                        return Ok(format!("Step: {}\n{}", step.name, tail.trim()));
                    }
                }
            }
        }
        Ok("No failed step output found.".to_string())
    }

    pub fn workflow_web_url(&self, pipeline_number: u64, workflow_id: &str) -> String {
        format!(
            "https://app.circleci.com/pipelines/github/Exynos7870-Revived-Beta/Releases/{}/workflows/{}",
            pipeline_number, workflow_id
        )
    }
}
