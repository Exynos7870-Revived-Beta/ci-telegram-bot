use crate::circleci::Job;
use crate::github::DeviceDownload;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Debug, Clone)]
pub struct TelegramClient {
    http: Client,
    token: String,
}

#[derive(Debug, Deserialize)]
pub struct TgResponse<T> {
    pub ok: bool,
    pub result: Option<T>,
}

#[derive(Debug, Deserialize)]
pub struct TgMessage {
    pub message_id: i64,
    pub chat: TgChat,
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgChat {
    pub id: i64,
}

#[derive(Debug, Deserialize)]
pub struct TgUser {
    pub id: i64,
    pub username: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgCallbackQuery {
    pub id: String,
    pub from: TgUser,
    pub message: Option<TgMessage>,
    pub data: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgUpdate {
    pub update_id: i64,
    pub message: Option<TgMessage>,
    pub callback_query: Option<TgCallbackQuery>,
}

impl TelegramClient {
    pub fn new(token: String) -> Self {
        Self {
            http: Client::new(),
            token,
        }
    }

    fn url(&self, method: &str) -> String {
        format!("https://api.telegram.org/bot{}/{}", self.token, method)
    }

    pub async fn get_updates(&self, offset: i64) -> Result<Vec<TgUpdate>, reqwest::Error> {
        let resp: TgResponse<Vec<TgUpdate>> = self
            .http
            .get(self.url("getUpdates"))
            .query(&[("offset", offset), ("timeout", 25)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.result.unwrap_or_default())
    }

    pub async fn send_message(
        &self,
        chat_id: i64,
        html: &str,
        reply_markup: Option<Value>,
    ) -> Result<TgMessage, reqwest::Error> {
        let mut body = json!({
            "chat_id": chat_id,
            "text": html,
            "parse_mode": "HTML",
            "disable_web_page_preview": true
        });
        if let Some(rm) = reply_markup {
            body["reply_markup"] = rm;
        }
        let resp: TgResponse<TgMessage> = self
            .http
            .post(self.url("sendMessage"))
            .json(&body)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.result.expect("sendMessage missing result"))
    }

    pub async fn edit_message_text(
        &self,
        chat_id: i64,
        message_id: i64,
        html: &str,
        reply_markup: Option<Value>,
    ) -> Result<(), reqwest::Error> {
        let mut body = json!({
            "chat_id": chat_id,
            "message_id": message_id,
            "text": html,
            "parse_mode": "HTML",
            "disable_web_page_preview": true
        });
        if let Some(rm) = reply_markup {
            body["reply_markup"] = rm;
        }
        let _ = self
            .http
            .post(self.url("editMessageText"))
            .json(&body)
            .send()
            .await?;
        Ok(())
    }

    pub async fn answer_callback(
        &self,
        callback_id: &str,
        text: &str,
        show_alert: bool,
    ) -> Result<(), reqwest::Error> {
        let _ = self
            .http
            .post(self.url("answerCallbackQuery"))
            .json(&json!({
                "callback_query_id": callback_id,
                "text": text,
                "show_alert": show_alert
            }))
            .send()
            .await?;
        Ok(())
    }
}

pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn branch_label(branch: &str) -> &str {
    match branch {
        "main" => "TWRP 12.1",
        "fox_12.1" => "OrangeFox 12.1",
        "pbrp_12.1" => "PBRP 12.1",
        "kernel-24" => "ZephyrKernel 24",
        _ => branch,
    }
}

pub fn format_workflow_message(
    branch: &str,
    workflow_name: &str,
    pipeline_number: u64,
    status: &str,
    jobs: &[Job],
    elapsed_mins: i64,
    release_tag: Option<&str>,
) -> String {
    let icon = match status {
        "success" => "✅",
        "failed" => "❌",
        "failing" => "⚠️",
        "canceled" => "🛑",
        _ => "🔨",
    };

    let total = jobs.len();
    let ok = jobs.iter().filter(|j| j.status == "success").count();
    let running = jobs.iter().filter(|j| j.status == "running").count();
    let failed: Vec<&str> = jobs
        .iter()
        .filter(|j| matches!(j.status.as_str(), "failed" | "infrastructure_fail" | "timedout"))
        .map(|j| j.name.as_str())
        .collect();
    let queued = jobs
        .iter()
        .filter(|j| matches!(j.status.as_str(), "not_running" | "queued" | "blocked"))
        .count();

    let filled = if total > 0 { (ok * 10) / total } else { 0 };
    let bar = format!(
        "[{}{}] {}/{}",
        "█".repeat(filled),
        "░".repeat(10 - filled),
        ok,
        total
    );

    let mut msg = format!(
        "{icon} <b>{}</b> — <code>{}</code>\n\
         Pipeline <b>#{}</b> • <code>{}</code> • {}m\n\
         <code>{}</code>\n\
         ✅ {}  ⚙️ {}  ⏳ {}  ❌ {}",
        escape_html(branch_label(branch)),
        escape_html(status),
        pipeline_number,
        escape_html(workflow_name),
        elapsed_mins,
        bar,
        ok,
        running,
        queued,
        failed.len()
    );

    if !failed.is_empty() {
        let preview = failed
            .iter()
            .take(8)
            .map(|n| escape_html(n))
            .collect::<Vec<_>>()
            .join(", ");
        msg.push_str(&format!("\n<b>Failed:</b> <code>{}</code>", preview));
        if failed.len() > 8 {
            msg.push_str(&format!(" (+{} more)", failed.len() - 8));
        }
    }

    if let Some(tag) = release_tag {
        msg.push_str(&format!("\n<b>Release:</b> <code>{}</code>", escape_html(tag)));
    }

    msg
}

pub fn build_keyboard(
    workflow_id: &str,
    workflow_url: &str,
    status: &str,
    release_url: Option<&str>,
    downloads: &[DeviceDownload],
    show_downloads: bool,
) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();

    let mut top_row = Vec::new();
    if let Some(rurl) = release_url {
        top_row.push(json!({ "text": "📦 GitHub Release", "url": rurl }));
    }
    top_row.push(json!({ "text": "🔧 CircleCI", "url": workflow_url }));
    rows.push(top_row);

    let mut admin_row = Vec::new();
    if matches!(status, "running" | "failing" | "on_hold") {
        admin_row.push(json!({
            "text": "🛑 Cancel",
            "callback_data": format!("cancel:{}", workflow_id)
        }));
    }
    if matches!(status, "failed" | "canceled") {
        admin_row.push(json!({
            "text": "🔄 Rerun Failed",
            "callback_data": format!("rerun:{}", workflow_id)
        }));
    }
    if !admin_row.is_empty() {
        rows.push(admin_row);
    }

    if status == "success" && !downloads.is_empty() {
        if show_downloads {
            rows.push(vec![json!({
                "text": "🔼 Hide Device Downloads",
                "callback_data": format!("hide:{}", workflow_id)
            })]);
            for chunk in downloads.chunks(3) {
                let row = chunk
                    .iter()
                    .map(|d| json!({ "text": format!("📥 {}", d.device), "url": d.url }))
                    .collect();
                rows.push(row);
            }
        } else {
            rows.push(vec![json!({
                "text": format!("📥 Device Downloads ({})", downloads.len()),
                "callback_data": format!("dl:{}", workflow_id)
            })]);
        }
    }

    json!({ "inline_keyboard": rows })
}
