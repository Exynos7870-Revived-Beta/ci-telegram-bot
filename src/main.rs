mod circleci;
mod github;
mod state;
mod telegram;

use chrono::{DateTime, Utc};
use circleci::CircleClient;
use reqwest::Client;
use state::{BotState, TrackedWorkflow};
use std::path::PathBuf;
use std::sync::Arc;
use telegram::{branch_label, build_keyboard, escape_html, format_workflow_message, TelegramClient};
use tokio::sync::Mutex;
use tracing::{error, info, warn};

const BRANCHES: &[&str] = &["main", "fox_12.1", "pbrp_12.1", "kernel-24"];

struct Config {
    tg_token: String,
    circle_token: String,
    chat_id: i64,
    admin_id: i64,
    project_slug: String,
    state_path: PathBuf,
}

impl Config {
    fn from_env() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
        Self {
            tg_token: std::env::var("TELEGRAM_BOT_TOKEN").expect("TELEGRAM_BOT_TOKEN not set"),
            circle_token: std::env::var("CIRCLECI_TOKEN").expect("CIRCLECI_TOKEN not set"),
            chat_id: std::env::var("TELEGRAM_CHAT_ID")
                .expect("TELEGRAM_CHAT_ID not set")
                .parse()
                .expect("Invalid TELEGRAM_CHAT_ID"),
            admin_id: std::env::var("TELEGRAM_ADMIN_ID")
                .expect("TELEGRAM_ADMIN_ID not set")
                .parse()
                .expect("Invalid TELEGRAM_ADMIN_ID"),
            project_slug: std::env::var("CIRCLECI_PROJECT_SLUG")
                .unwrap_or_else(|_| "gh/Exynos7870-Revived-Beta/Releases".into()),
            state_path: std::env::var("STATE_PATH")
                .map(PathBuf::from)
                .unwrap_or_else(|_| {
                    PathBuf::from(home).join(".local/state/ci-telegram-bot/state.json")
                }),
        }
    }
}

fn elapsed_minutes(created_at: &str, stopped_at: Option<&str>) -> i64 {
    let start = DateTime::parse_from_rfc3339(created_at)
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now());
    let end = stopped_at
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);
    ((end - start).num_seconds() / 60).max(0)
}

fn is_terminal(status: &str) -> bool {
    matches!(
        status,
        "success" | "failed" | "error" | "canceled" | "unauthorized"
    )
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    let cfg = Arc::new(Config::from_env());
    let circle = Arc::new(CircleClient::new(
        cfg.circle_token.clone(),
        cfg.project_slug.clone(),
    ));
    let tg = Arc::new(TelegramClient::new(cfg.tg_token.clone()));
    let gh_http = Arc::new(Client::new());
    let state = Arc::new(Mutex::new(BotState::load(&cfg.state_path)));

    // Seed already-finished workflows on cold start so we don't spam old history
    {
        let mut st = state.lock().await;
        if st.seen_workflows.is_empty() && st.tracked.is_empty() {
            for &branch in BRANCHES {
                if let Ok(Some(pipe)) = circle.latest_pipeline(branch).await {
                    if let Ok(wfs) = circle.pipeline_workflows(&pipe.id).await {
                        for wf in wfs {
                            if is_terminal(&wf.status) {
                                st.seen_workflows.insert(wf.id);
                            }
                        }
                    }
                }
            }
            st.save(&cfg.state_path);
            info!("Seeded initial seen workflows");
        }
    }

    let c_watch = Arc::clone(&circle);
    let tg_watch = Arc::clone(&tg);
    let gh_watch = Arc::clone(&gh_http);
    let st_watch = Arc::clone(&state);
    let cfg_watch = Arc::clone(&cfg);

    let watcher = tokio::spawn(async move {
        loop {
            if let Err(e) =
                poll_circleci(&cfg_watch, &c_watch, &tg_watch, &gh_watch, &st_watch).await
            {
                warn!("CircleCI poll error: {}", e);
            }
            let has_active = {
                let st = st_watch.lock().await;
                st.tracked.values().any(|w| !is_terminal(&w.last_status))
            };
            let secs = if has_active { 20 } else { 45 };
            tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
        }
    });

    let c_bot = Arc::clone(&circle);
    let tg_bot = Arc::clone(&tg);
    let gh_bot = Arc::clone(&gh_http);
    let st_bot = Arc::clone(&state);
    let cfg_bot = Arc::clone(&cfg);

    let bot_loop = tokio::spawn(async move {
        loop {
            if let Err(e) = poll_telegram(&cfg_bot, &c_bot, &tg_bot, &gh_bot, &st_bot).await {
                warn!("Telegram poll error: {}", e);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    });

    let _ = tokio::join!(watcher, bot_loop);
}

async fn poll_circleci(
    cfg: &Config,
    circle: &CircleClient,
    tg: &TelegramClient,
    gh_http: &Client,
    state: &Mutex<BotState>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for &branch in BRANCHES {
        let Some(pipe) = circle.latest_pipeline(branch).await? else {
            continue;
        };
        let wfs = circle.pipeline_workflows(&pipe.id).await?;
        for wf in wfs {
            let already = {
                let st = state.lock().await;
                st.seen_workflows.contains(&wf.id) || st.tracked.contains_key(&wf.id)
            };
            if already {
                continue;
            }

            let jobs = circle.workflow_jobs(&wf.id).await.unwrap_or_default();
            let elapsed = elapsed_minutes(&wf.created_at, wf.stopped_at.as_deref());
            let mut rel_url = None;
            let mut rel_tag = None;
            let mut downloads = Vec::new();
            if wf.status == "success" {
                if let Ok(Some(rel)) = github::latest_release_for_branch(gh_http, branch).await {
                    downloads = github::device_downloads(&rel, branch);
                    rel_url = Some(rel.html_url);
                    rel_tag = Some(rel.tag_name);
                }
            }

            let text = format_workflow_message(
                branch,
                &wf.name,
                pipe.number,
                &wf.status,
                &jobs,
                elapsed,
                rel_tag.as_deref(),
            );
            let wf_url = circle.workflow_web_url(pipe.number, &wf.id);
            let kb = build_keyboard(
                &wf.id,
                &wf_url,
                &wf.status,
                rel_url.as_deref(),
                &downloads,
                false,
            );
            let msg = tg.send_message(cfg.chat_id, &text, Some(kb)).await?;
            info!("Posted new workflow {} ({}) -> msg {}", wf.id, branch, msg.message_id);

            let mut st = state.lock().await;
            st.seen_workflows.insert(wf.id.clone());
            st.tracked.insert(
                wf.id.clone(),
                TrackedWorkflow {
                    workflow_id: wf.id,
                    branch: branch.to_string(),
                    workflow_name: wf.name,
                    pipeline_number: pipe.number,
                    chat_id: cfg.chat_id,
                    message_id: msg.message_id,
                    last_status: wf.status,
                    last_summary: text,
                    show_downloads: false,
                    release_url: rel_url,
                    release_tag: rel_tag,
                },
            );
            st.save(&cfg.state_path);
        }
    }

    let active_ids: Vec<String> = {
        let st = state.lock().await;
        st.tracked
            .values()
            .filter(|w| !is_terminal(&w.last_status))
            .map(|w| w.workflow_id.clone())
            .collect()
    };

    for wf_id in active_ids {
        let wf = match circle.workflow(&wf_id).await {
            Ok(w) => w,
            Err(e) => {
                warn!("Failed fetching workflow {}: {}", wf_id, e);
                continue;
            }
        };
        let jobs = circle.workflow_jobs(&wf_id).await.unwrap_or_default();
        let tracked = {
            let st = state.lock().await;
            st.tracked.get(&wf_id).cloned()
        };
        let Some(mut tw) = tracked else {
            continue;
        };

        let elapsed = elapsed_minutes(&wf.created_at, wf.stopped_at.as_deref());
        let mut downloads = Vec::new();
        if wf.status == "success" {
            if let Ok(Some(rel)) = github::latest_release_for_branch(gh_http, &tw.branch).await {
                downloads = github::device_downloads(&rel, &tw.branch);
                tw.release_url = Some(rel.html_url);
                tw.release_tag = Some(rel.tag_name);
            }
        }

        let text = format_workflow_message(
            &tw.branch,
            &tw.workflow_name,
            tw.pipeline_number,
            &wf.status,
            &jobs,
            elapsed,
            tw.release_tag.as_deref(),
        );

        if text != tw.last_summary || wf.status != tw.last_status {
            let wf_url = circle.workflow_web_url(tw.pipeline_number, &wf_id);
            let kb = build_keyboard(
                &wf_id,
                &wf_url,
                &wf.status,
                tw.release_url.as_deref(),
                &downloads,
                tw.show_downloads,
            );
            if let Err(e) = tg
                .edit_message_text(tw.chat_id, tw.message_id, &text, Some(kb))
                .await
            {
                error!("Failed editing message {}: {}", tw.message_id, e);
            } else {
                tw.last_status = wf.status;
                tw.last_summary = text;
                let mut st = state.lock().await;
                st.tracked.insert(wf_id, tw);
                st.save(&cfg.state_path);
            }
        }
    }

    Ok(())
}

async fn poll_telegram(
    cfg: &Config,
    circle: &CircleClient,
    tg: &TelegramClient,
    gh_http: &Client,
    state: &Mutex<BotState>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let offset = { state.lock().await.tg_offset };
    let updates = tg.get_updates(offset).await?;
    for upd in updates {
        {
            let mut st = state.lock().await;
            if upd.update_id >= st.tg_offset {
                st.tg_offset = upd.update_id + 1;
                st.save(&cfg.state_path);
            }
        }

        if let Some(msg) = upd.message {
            if let Some(text) = msg.text.as_deref() {
                let cmd = text.split_whitespace().next().unwrap_or("");
                if cmd == "/status" || cmd.starts_with("/status@") {
                    let mut lines = vec!["<b>CircleCI Latest Status</b>".to_string()];
                    for &branch in BRANCHES {
                        match circle.latest_pipeline(branch).await {
                            Ok(Some(pipe)) => {
                                let wfs = circle.pipeline_workflows(&pipe.id).await.unwrap_or_default();
                                if let Some(wf) = wfs.first() {
                                    let jobs = circle.workflow_jobs(&wf.id).await.unwrap_or_default();
                                    let ok = jobs.iter().filter(|j| j.status == "success").count();
                                    let icon = match wf.status.as_str() {
                                        "success" => "✅",
                                        "failed" | "failing" => "❌",
                                        "canceled" => "🛑",
                                        _ => "🔨",
                                    };
                                    lines.push(format!(
                                        "{icon} <b>{}</b> (#{}) — <code>{}</code> ({}/{})",
                                        escape_html(branch_label(branch)),
                                        pipe.number,
                                        escape_html(&wf.status),
                                        ok,
                                        jobs.len()
                                    ));
                                }
                            }
                            _ => lines.push(format!(
                                "❓ <b>{}</b> — unavailable",
                                escape_html(branch_label(branch))
                            )),
                        }
                    }
                    let _ = tg.send_message(msg.chat.id, &lines.join("\n"), None).await;
                }
            }
        }

        if let Some(cb) = upd.callback_query {
            let Some(data) = cb.data.as_deref() else {
                continue;
            };
            let Some((action, wf_id)) = data.split_once(':') else {
                continue;
            };

            match action {
                "dl" | "hide" => {
                    let show = action == "dl";
                    let tw_opt = { state.lock().await.tracked.get(wf_id).cloned() };
                    if let Some(mut tw) = tw_opt {
                        let mut downloads = Vec::new();
                        if let Ok(Some(rel)) =
                            github::latest_release_for_branch(gh_http, &tw.branch).await
                        {
                            downloads = github::device_downloads(&rel, &tw.branch);
                            tw.release_url = Some(rel.html_url);
                            tw.release_tag = Some(rel.tag_name);
                        }
                        tw.show_downloads = show;
                        let wf_url = circle.workflow_web_url(tw.pipeline_number, wf_id);
                        let kb = build_keyboard(
                            wf_id,
                            &wf_url,
                            &tw.last_status,
                            tw.release_url.as_deref(),
                            &downloads,
                            show,
                        );
                        let _ = tg
                            .edit_message_text(tw.chat_id, tw.message_id, &tw.last_summary, Some(kb))
                            .await;
                        let mut st = state.lock().await;
                        st.tracked.insert(wf_id.to_string(), tw);
                        st.save(&cfg.state_path);
                        let _ = tg.answer_callback(&cb.id, "", false).await;
                    } else {
                        let _ = tg
                            .answer_callback(&cb.id, "Workflow not in cache.", true)
                            .await;
                    }
                }
                "rerun" | "cancel" => {
                    if cb.from.id != cfg.admin_id {
                        let _ = tg
                            .answer_callback(&cb.id, "Admin only action.", true)
                            .await;
                        continue;
                    }
                    if action == "rerun" {
                        match circle.rerun_from_failed(wf_id).await {
                            Ok(new_wf) => {
                                let _ = tg
                                    .answer_callback(
                                        &cb.id,
                                        &format!("Rerun started: {}", &new_wf[..8.min(new_wf.len())]),
                                        true,
                                    )
                                    .await;
                            }
                            Err(e) => {
                                let _ = tg
                                    .answer_callback(&cb.id, &format!("Rerun failed: {}", e), true)
                                    .await;
                            }
                        }
                    } else {
                        match circle.cancel_workflow(wf_id).await {
                            Ok(()) => {
                                let _ = tg
                                    .answer_callback(&cb.id, "Workflow cancellation requested.", true)
                                    .await;
                            }
                            Err(e) => {
                                let _ = tg
                                    .answer_callback(&cb.id, &format!("Cancel failed: {}", e), true)
                                    .await;
                            }
                        }
                    }
                }
                _ => {
                    let _ = tg.answer_callback(&cb.id, "", false).await;
                }
            }
        }
    }
    Ok(())
}
