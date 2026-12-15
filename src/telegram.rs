use crate::circleci::Job;
use crate::github::{format_bytes, DeviceDownload, DEVICES};
use reqwest::multipart::{Form, Part};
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
    pub result: Option<T>,
}

#[derive(Debug, Deserialize)]
pub struct TgDocument {
    pub file_id: String,
    pub file_name: Option<String>,
    pub file_size: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct TgFile {
    pub file_path: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgMessage {
    pub message_id: i64,
    pub from: Option<TgUser>,
    pub chat: TgChat,
    pub text: Option<String>,
    pub document: Option<TgDocument>,
}

#[derive(Debug, Deserialize)]
pub struct TgChat {
    pub id: i64,
}

#[derive(Debug, Deserialize)]
pub struct TgUser {
    pub id: i64,
    pub username: Option<String>,
    pub first_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgCallbackQuery {
    pub id: String,
    pub from: TgUser,
    pub message: Option<TgMessage>,
    pub data: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct TgInlineQuery {
    pub id: String,
    pub query: String,
}

#[derive(Debug, Deserialize)]
pub struct TgUpdate {
    pub update_id: i64,
    pub message: Option<TgMessage>,
    pub callback_query: Option<TgCallbackQuery>,
    pub inline_query: Option<TgInlineQuery>,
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

    pub async fn set_my_commands(&self) -> Result<(), reqwest::Error> {
        let cmds = json!([
            {"command": "builds", "description": "Live status of all 4 CI pipelines"},
            {"command": "releases", "description": "Latest GitHub Releases for all builds"},
            {"command": "devices", "description": "19-device picker for direct downloads"},
            {"command": "get", "description": "Downloads & Send-to-Chat (codename or SM-model)"},
            {"command": "matrix", "description": "19-device tester pass/fail matrix"},
            {"command": "test", "description": "Log test result: /test <dev> <type> <pass|fail>"},
            {"command": "changes", "description": "Latest 5 Git commits (twrp|ofox|pbrp|kernel)"},
            {"command": "inspect", "description": "Fetch error log tail for a CircleCI job #"},
            {"command": "health", "description": "Bot uptime & laptop build-box health"},
            {"command": "build", "description": "Admin: trigger CI (twrp|ofox|pbrp|kernel)"},
            {"command": "rerun", "description": "Admin: rerun failed jobs (twrp|ofox|pbrp|kernel)"},
            {"command": "cancel", "description": "Admin: cancel running CI (twrp|ofox|pbrp|kernel)"},
            {"command": "help", "description": "Show bot commands and shortcuts"}
        ]);
        let _ = self
            .http
            .post(self.url("setMyCommands"))
            .json(&json!({ "commands": cmds }))
            .send()
            .await?;
        Ok(())
    }

    pub async fn pin_chat_message(&self, chat_id: i64, message_id: i64) -> Result<(), reqwest::Error> {
        let _ = self
            .http
            .post(self.url("pinChatMessage"))
            .json(&json!({
                "chat_id": chat_id,
                "message_id": message_id,
                "disable_notification": true
            }))
            .send()
            .await?;
        Ok(())
    }

    pub async fn get_file_bytes(&self, file_id: &str) -> Result<Vec<u8>, reqwest::Error> {
        let resp: TgResponse<TgFile> = self
            .http
            .get(self.url("getFile"))
            .query(&[("file_id", file_id)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let path = resp
            .result
            .and_then(|f| f.file_path)
            .unwrap_or_default();
        let dl_url = format!("https://api.telegram.org/file/bot{}/{}", self.token, path);
        let bytes = self.http.get(&dl_url).send().await?.error_for_status()?.bytes().await?;
        Ok(bytes.to_vec())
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

    pub async fn send_document_bytes(
        &self,
        chat_id: i64,
        filename: String,
        bytes: Vec<u8>,
        caption_html: &str,
    ) -> Result<TgMessage, reqwest::Error> {
        let part = Part::bytes(bytes).file_name(filename);
        let form = Form::new()
            .text("chat_id", chat_id.to_string())
            .text("caption", caption_html.to_string())
            .text("parse_mode", "HTML")
            .part("document", part);
        let resp: TgResponse<TgMessage> = self
            .http
            .post(self.url("sendDocument"))
            .multipart(form)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.result.expect("sendDocument missing result"))
    }

    pub async fn send_document_id(
        &self,
        chat_id: i64,
        file_id: &str,
        caption_html: &str,
    ) -> Result<TgMessage, reqwest::Error> {
        let resp: TgResponse<TgMessage> = self
            .http
            .post(self.url("sendDocument"))
            .json(&json!({
                "chat_id": chat_id,
                "document": file_id,
                "caption": caption_html,
                "parse_mode": "HTML"
            }))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok(resp.result.expect("sendDocument missing result"))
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

    pub async fn answer_inline_query(
        &self,
        inline_query_id: &str,
        results: Value,
    ) -> Result<(), reqwest::Error> {
        let _ = self
            .http
            .post(self.url("answerInlineQuery"))
            .json(&json!({
                "inline_query_id": inline_query_id,
                "results": results,
                "cache_time": 60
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
    commit_line: Option<&str>,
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
         Pipeline <b>#{}</b> • <code>{}</code> • {}m\n",
        escape_html(branch_label(branch)),
        escape_html(status),
        pipeline_number,
        escape_html(workflow_name),
        elapsed_mins
    );

    if let Some(cl) = commit_line {
        msg.push_str(&format!("🔀 {}\n", escape_html(cl)));
    }

    msg.push_str(&format!(
        "<code>{}</code>\n✅ {}  ⚙️ {}  ⏳ {}  ❌ {}",
        bar,
        ok,
        running,
        queued,
        failed.len()
    ));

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
    has_failed_jobs: bool,
) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();

    let mut top_row = Vec::new();
    if let Some(rurl) = release_url {
        top_row.push(json!({ "text": "📦 GitHub Release", "url": rurl }));
    }
    top_row.push(json!({ "text": "🔧 CircleCI", "url": workflow_url }));
    rows.push(top_row);

    let mut action_row = Vec::new();
    if has_failed_jobs {
        action_row.push(json!({
            "text": "📋 Error Log",
            "callback_data": format!("err:{}", workflow_id)
        }));
    }
    if matches!(status, "running" | "failing" | "on_hold") {
        action_row.push(json!({
            "text": "🛑 Cancel",
            "callback_data": format!("cancel:{}", workflow_id)
        }));
    }
    if matches!(status, "failed" | "canceled") {
        action_row.push(json!({
            "text": "🔄 Rerun Failed",
            "callback_data": format!("rerun:{}", workflow_id)
        }));
    }
    if !action_row.is_empty() {
        rows.push(action_row);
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

pub fn build_device_keyboard(device: &str, downloads: &[DeviceDownload], with_send_buttons: bool) -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for chunk in downloads.chunks(2) {
        let row = chunk
            .iter()
            .map(|d| {
                json!({
                    "text": format!("{} ({})", d.label, format_bytes(d.size)),
                    "url": d.url
                })
            })
            .collect();
        rows.push(row);
    }

    if with_send_buttons {
        let send_keys = ["twrp_img", "fox_zip", "pbrp_zip", "k_susfs"];
        let send_btns: Vec<Value> = downloads
            .iter()
            .filter(|d| send_keys.contains(&d.key.as_str()) && d.size < 49 * 1024 * 1024)
            .map(|d| {
                json!({
                    "text": format!("📤 {}", d.label),
                    "callback_data": format!("send:{}:{}", device, d.key)
                })
            })
            .collect();
        for chunk in send_btns.chunks(2) {
            rows.push(chunk.to_vec());
        }
        rows.push(vec![json!({
            "text": "📖 How to Flash",
            "callback_data": format!("flash:{}", device)
        })]);
    }

    json!({ "inline_keyboard": rows })
}

pub fn build_devices_picker() -> Value {
    let mut rows: Vec<Vec<Value>> = Vec::new();
    for chunk in DEVICES.chunks(3) {
        let row = chunk
            .iter()
            .map(|&d| {
                json!({
                    "text": d,
                    "callback_data": format!("dev:{}", d)
                })
            })
            .collect();
        rows.push(row);
    }
    json!({ "inline_keyboard": rows })
}
