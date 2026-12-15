mod circleci;
mod github;
mod state;
mod telegram;

use chrono::{DateTime, Utc};
use circleci::{CircleClient, Pipeline};
use github::{diagnose_log, resolve_device_alias, GitHubClient};
use serde_json::json;
use sha2::{Digest, Sha256};
use state::{BotState, CachedFile, TestReport, TrackedWorkflow};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use telegram::{
    branch_label, build_device_keyboard, build_devices_picker, build_keyboard, escape_html,
    format_workflow_message, TelegramClient,
};
use tokio::sync::Mutex;
use tracing::{error, info, warn};

const BRANCHES: &[&str] = &["main", "fox_12.1", "pbrp_12.1", "kernel-24"];

struct Config {
    tg_token: String,
    circle_token: String,
    gh_token: Option<String>,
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
            gh_token: std::env::var("GITHUB_TOKEN").ok().filter(|s| !s.is_empty()),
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

fn format_commit_line(pipe: &Pipeline) -> Option<String> {
    let vcs = pipe.vcs.as_ref()?;
    let sha = vcs.revision.as_deref().unwrap_or("");
    let short_sha = &sha[..7.min(sha.len())];
    let subj = vcs
        .commit
        .as_ref()
        .and_then(|c| c.subject.as_deref())
        .unwrap_or("");
    if short_sha.is_empty() && subj.is_empty() {
        None
    } else if subj.is_empty() {
        Some(short_sha.to_string())
    } else {
        let trimmed: String = subj.chars().take(72).collect();
        Some(format!("{} • {}", short_sha, trimmed))
    }
}

fn resolve_branch_alias(arg: &str) -> Option<&'static str> {
    match arg.trim().to_lowercase().as_str() {
        "twrp" | "main" | "twrp-12.1" => Some("main"),
        "ofox" | "fox" | "fox_12.1" | "orangefox" => Some("fox_12.1"),
        "pbrp" | "pbrp_12.1" => Some("pbrp_12.1"),
        "kernel" | "kernel-24" | "zephyr" => Some("kernel-24"),
        _ => None,
    }
}

fn resolve_test_kind(arg: &str) -> Option<&'static str> {
    match arg.trim().to_lowercase().as_str() {
        "twrp" => Some("twrp"),
        "ofox" | "fox" | "orangefox" => Some("ofox"),
        "pbrp" => Some("pbrp"),
        "kernel" | "k24" | "zephyr" => Some("kernel"),
        _ => None,
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    let started_at = Instant::now();
    let cfg = Arc::new(Config::from_env());
    let circle = Arc::new(CircleClient::new(
        cfg.circle_token.clone(),
        cfg.project_slug.clone(),
    ));
    let tg = Arc::new(TelegramClient::new(cfg.tg_token.clone()));
    let gh = Arc::new(GitHubClient::new(cfg.gh_token.clone()));
    let state = Arc::new(Mutex::new(BotState::load(&cfg.state_path)));
    let stalled_alerted = Arc::new(Mutex::new(HashSet::<String>::new()));

    let _ = tg.set_my_commands().await;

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
    let gh_watch = Arc::clone(&gh);
    let st_watch = Arc::clone(&state);
    let cfg_watch = Arc::clone(&cfg);
    let stalled_watch = Arc::clone(&stalled_alerted);

    let watcher = tokio::spawn(async move {
        loop {
            if let Err(e) = poll_circleci(
                &cfg_watch,
                &c_watch,
                &tg_watch,
                &gh_watch,
                &st_watch,
                &stalled_watch,
            )
            .await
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
    let gh_bot = Arc::clone(&gh);
    let st_bot = Arc::clone(&state);
    let cfg_bot = Arc::clone(&cfg);

    let bot_loop = tokio::spawn(async move {
        loop {
            if let Err(e) =
                poll_telegram(&cfg_bot, &c_bot, &tg_bot, &gh_bot, &st_bot, started_at).await
            {
                warn!("Telegram poll error: {}", e);
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    });

    tokio::select! {
        _ = watcher => {},
        _ = bot_loop => {},
        _ = tokio::signal::ctrl_c() => {
            info!("Shutdown signal received, flushing state...");
            let st = state.lock().await;
            st.save(&cfg.state_path);
        }
    }
}

async fn poll_circleci(
    cfg: &Config,
    circle: &CircleClient,
    tg: &TelegramClient,
    gh: &GitHubClient,
    state: &Mutex<BotState>,
    stalled_alerted: &Mutex<HashSet<String>>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    for &branch in BRANCHES {
        let Some(pipe) = circle.latest_pipeline(branch).await? else {
            continue;
        };
        let commit_line = format_commit_line(&pipe);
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
            let has_failed = jobs
                .iter()
                .any(|j| matches!(j.status.as_str(), "failed" | "infrastructure_fail" | "timedout"));
            let elapsed = elapsed_minutes(&wf.created_at, wf.stopped_at.as_deref());
            let mut rel_url = None;
            let mut rel_tag = None;
            let mut downloads = Vec::new();
            if wf.status == "success" {
                if let Ok(Some(rel)) = gh.latest_release_for_branch(branch, true).await {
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
                commit_line.as_deref(),
            );
            let wf_url = circle.workflow_web_url(pipe.number, &wf.id);
            let kb = build_keyboard(
                &wf.id,
                &wf_url,
                &wf.status,
                rel_url.as_deref(),
                &downloads,
                false,
                has_failed,
            );
            let msg = tg.send_message(cfg.chat_id, &text, Some(kb)).await?;
            info!("Posted new workflow {} ({}) -> msg {}", wf.id, branch, msg.message_id);
            if wf.status == "success" {
                let _ = tg.pin_chat_message(cfg.chat_id, msg.message_id).await;
            }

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
                    commit_line: commit_line.clone(),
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

        // Stalled job watchdog (>50m running)
        for j in &jobs {
            if j.status == "running" {
                if let Some(sa) = &j.started_at {
                    let mins = elapsed_minutes(sa, None);
                    if mins >= 50 {
                        let key = format!("{}:{}", wf_id, j.name);
                        let mut alerted = stalled_alerted.lock().await;
                        if !alerted.contains(&key) {
                            alerted.insert(key);
                            let _ = tg
                                .send_message(
                                    cfg.chat_id,
                                    &format!("⏰ <b>Stalled job alert:</b> <code>{}</code> running {}m", escape_html(&j.name), mins),
                                    None,
                                )
                                .await;
                        }
                    }
                }
            }
        }

        let has_failed = jobs
            .iter()
            .any(|j| matches!(j.status.as_str(), "failed" | "infrastructure_fail" | "timedout"));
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
            if let Ok(Some(rel)) = gh.latest_release_for_branch(&tw.branch, true).await {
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
            tw.commit_line.as_deref(),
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
                has_failed,
            );
            if let Err(e) = tg
                .edit_message_text(tw.chat_id, tw.message_id, &text, Some(kb))
                .await
            {
                error!("Failed editing message {}: {}", tw.message_id, e);
            } else {
                let became_success = tw.last_status != "success" && wf.status == "success";
                tw.last_status = wf.status;
                tw.last_summary = text;
                let mut st = state.lock().await;
                st.tracked.insert(wf_id, tw.clone());
                st.save(&cfg.state_path);
                if became_success {
                    let _ = tg.pin_chat_message(tw.chat_id, tw.message_id).await;
                }
            }
        }
    }

    Ok(())
}

fn format_device_status_line(state: &BotState, dev: &str) -> String {
    let mut parts = Vec::new();
    for (k, label) in [
        ("twrp", "TWRP"),
        ("ofox", "OFOX"),
        ("pbrp", "PBRP"),
        ("kernel", "K24"),
    ] {
        let icon = match state.test_matrix.get(dev).and_then(|m| m.get(k)) {
            Some(r) if r.passed => "✅",
            Some(_) => "❌",
            None => "⬜",
        };
        parts.push(format!("{}{}", icon, label));
    }
    parts.join(" ")
}

async fn handle_device_lookup(
    tg: &TelegramClient,
    gh: &GitHubClient,
    state: &Mutex<BotState>,
    chat_id: i64,
    dev_raw: &str,
) {
    let Some(dev) = resolve_device_alias(dev_raw) else {
        let list = github::DEVICES.join(", ");
        let _ = tg
            .send_message(
                chat_id,
                &format!(
                    "❓ Unknown device <code>{}</code>.\n<b>Supported (19):</b> <code>{}</code>\n<i>Tip: You can also use Samsung model numbers like <code>#sm-j710f</code> or <code>#j7prime</code>.</i>",
                    escape_html(dev_raw),
                    escape_html(&list)
                ),
                None,
            )
            .await;
        return;
    };

    match gh.fetch_releases(false).await {
        Ok(rels) => {
            let dls = github::device_all_downloads(&rels, dev);
            if dls.is_empty() {
                let _ = tg
                    .send_message(
                        chat_id,
                        &format!("No release assets found yet for <code>{}</code>.", escape_html(dev)),
                        None,
                    )
                    .await;
                return;
            }
            let status_line = {
                let st = state.lock().await;
                format_device_status_line(&st, dev)
            };
            let text = format!(
                "📱 <b>Downloads for <code>{}</code></b>\n<b>Tested:</b> {}\nTap a link to download, or 📤 to upload directly into Telegram:",
                escape_html(dev),
                status_line
            );
            let kb = build_device_keyboard(dev, &dls, true);
            let _ = tg.send_message(chat_id, &text, Some(kb)).await;
        }
        Err(e) => {
            let _ = tg
                .send_message(chat_id, &format!("GitHub API error: {}", escape_html(&e.to_string())), None)
                .await;
        }
    }
}

async fn poll_telegram(
    cfg: &Config,
    circle: &CircleClient,
    tg: &TelegramClient,
    gh: &GitHubClient,
    state: &Mutex<BotState>,
    started_at: Instant,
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

        if let Some(iq) = upd.inline_query {
            let q = iq.query.trim().to_lowercase();
            let alias = resolve_device_alias(&q);
            let matching: Vec<&str> = if let Some(exact) = alias {
                vec![exact]
            } else {
                github::DEVICES
                    .iter()
                    .copied()
                    .filter(|d| q.is_empty() || d.contains(&q))
                    .take(10)
                    .collect()
            };
            let mut results = Vec::new();
            if let Ok(rels) = gh.fetch_releases(false).await {
                for dev in matching {
                    let dls = github::device_all_downloads(&rels, dev);
                    if dls.is_empty() {
                        continue;
                    }
                    let kb = build_device_keyboard(dev, &dls, false);
                    results.push(json!({
                        "type": "article",
                        "id": dev,
                        "title": format!("📱 {} — Exynos 7870 Downloads", dev),
                        "description": format!("{} files (TWRP, OrangeFox, PBRP, ZephyrKernel 24)", dls.len()),
                        "input_message_content": {
                            "message_text": format!("📱 <b>Downloads for <code>{}</code></b>", escape_html(dev)),
                            "parse_mode": "HTML"
                        },
                        "reply_markup": kb
                    }));
                }
            }
            let _ = tg.answer_inline_query(&iq.id, json!(results)).await;
        }

        if let Some(msg) = upd.message {
            // Auto-diagnose uploaded .log / .txt files (<5 MB)
            if let Some(doc) = &msg.document {
                let fname = doc.file_name.as_deref().unwrap_or("");
                let fsize = doc.file_size.unwrap_or(0);
                if fsize > 0
                    && fsize < 5 * 1024 * 1024
                    && (fname.ends_with(".log")
                        || fname.ends_with(".txt")
                        || fname.contains("ramoops")
                        || fname.contains("last_kmsg"))
                {
                    if let Ok(bytes) = tg.get_file_bytes(&doc.file_id).await {
                        let txt = String::from_utf8_lossy(&bytes);
                        let findings = diagnose_log(&txt);
                        if !findings.is_empty() {
                            let reply = format!(
                                "🔍 <b>Auto-Diagnosis for <code>{}</code></b>\n{}",
                                escape_html(fname),
                                findings.join("\n")
                            );
                            let _ = tg.send_message(msg.chat.id, &reply, None).await;
                        }
                    }
                }
            }

            if let Some(text) = msg.text.as_deref() {
                let trimmed = text.trim();
                if let Some(tag) = trimmed.strip_prefix('#') {
                    let dev = tag.split_whitespace().next().unwrap_or("");
                    if !dev.is_empty() {
                        handle_device_lookup(tg, gh, state, msg.chat.id, dev).await;
                    }
                    continue;
                }

                let mut parts = trimmed.split_whitespace();
                let raw_cmd = parts.next().unwrap_or("");
                let cmd = raw_cmd.split('@').next().unwrap_or("").to_lowercase();
                let arg = parts.next().unwrap_or("");

                match cmd.as_str() {
                    "/help" | "/start" => {
                        let help = "<b>Exynos 7870 CI Bot</b>\n\
                            • <code>/builds</code> or <code>/status</code> — Live CI status\n\
                            • <code>/releases</code> — Latest GitHub releases\n\
                            • <code>/devices</code> — Interactive 19-device picker\n\
                            • <code>/get &lt;dev|model&gt;</code> or <code>#&lt;dev&gt;</code> — Downloads + 📤 upload (e.g. <code>#j7xelte</code>, <code>#sm-j710f</code>)\n\
                            • <code>/test &lt;dev&gt; &lt;twrp|ofox|pbrp|kernel&gt; &lt;pass|fail&gt; [note]</code> — Log tester result\n\
                            • <code>/matrix</code> — 19-device test matrix\n\
                            • <code>/changes &lt;twrp|ofox|pbrp|kernel&gt;</code> — Latest 5 commits\n\
                            • <code>/inspect &lt;job#&gt;</code> — Failed step log tail\n\
                            • <code>/health</code> — Bot uptime & cache stats\n\
                            • <i>Upload any .log/.txt/ramoops file for automatic diagnostics</i>\n\
                            • <code>/build</code> / <code>/rerun</code> / <code>/cancel</code> <code>&lt;twrp|ofox|pbrp|kernel&gt;</code> (Admin)";
                        let _ = tg.send_message(msg.chat.id, help, None).await;
                    }
                    "/health" => {
                        let up_mins = started_at.elapsed().as_secs() / 60;
                        let (tracked_cnt, cached_cnt) = {
                            let st = state.lock().await;
                            (st.tracked.len(), st.file_cache.len())
                        };
                        let gh_mode = if cfg.gh_token.is_some() { "5000/hr auth" } else { "60/hr unauth" };
                        let _ = tg
                            .send_message(
                                msg.chat.id,
                                &format!(
                                    "💚 <b>Bot Health</b>\n• Uptime: <code>{}m</code>\n• Tracked workflows: <code>{}</code>\n• Cached TG files: <code>{}</code>\n• GitHub API: <code>{}</code>",
                                    up_mins, tracked_cnt, cached_cnt, gh_mode
                                ),
                                None,
                            )
                            .await;
                    }
                    "/devices" => {
                        let kb = build_devices_picker();
                        let _ = tg
                            .send_message(
                                msg.chat.id,
                                "📱 <b>Select a device</b> (19 supported Exynos 7870 models):",
                                Some(kb),
                            )
                            .await;
                    }
                    "/test" => {
                        let kind_arg = parts.next().unwrap_or("");
                        let res_arg = parts.next().unwrap_or("");
                        let note_rest: Vec<&str> = parts.collect();
                        let Some(dev) = resolve_device_alias(arg) else {
                            let _ = tg
                                .send_message(msg.chat.id, "Unknown device codename or model.", None)
                                .await;
                            continue;
                        };
                        let Some(kind) = resolve_test_kind(kind_arg) else {
                            let _ = tg
                                .send_message(
                                    msg.chat.id,
                                    "Usage: <code>/test j7xelte ofox pass [note]</code>",
                                    None,
                                )
                                .await;
                            continue;
                        };
                        let passed = match res_arg.to_lowercase().as_str() {
                            "pass" | "ok" | "working" | "boot" | "booted" => true,
                            "fail" | "broken" | "bug" | "bootloop" => false,
                            _ => {
                                let _ = tg
                                    .send_message(
                                        msg.chat.id,
                                        "Result must be <code>pass</code> or <code>fail</code>.",
                                        None,
                                    )
                                    .await;
                                continue;
                            }
                        };
                        let reporter = msg
                            .from
                            .as_ref()
                            .and_then(|u| u.username.clone().or_else(|| u.first_name.clone()))
                            .unwrap_or_else(|| "tester".to_string());
                        let note = if note_rest.is_empty() {
                            None
                        } else {
                            Some(note_rest.join(" "))
                        };
                        let report = TestReport {
                            passed,
                            reporter: reporter.clone(),
                            note: note.clone(),
                            timestamp: Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(),
                        };
                        {
                            let mut st = state.lock().await;
                            st.test_matrix
                                .entry(dev.to_string())
                                .or_default()
                                .insert(kind.to_string(), report);
                            st.save(&cfg.state_path);
                        }
                        let icon = if passed { "✅" } else { "❌" };
                        let note_txt = note.map(|n| format!(" — <i>{}</i>", escape_html(&n))).unwrap_or_default();
                        let _ = tg
                            .send_message(
                                msg.chat.id,
                                &format!(
                                    "{icon} Logged <b>{}</b> [<code>{}</code>] by @{}{}",
                                    escape_html(dev),
                                    escape_html(kind),
                                    escape_html(&reporter),
                                    note_txt
                                ),
                                None,
                            )
                            .await;
                    }
                    "/matrix" => {
                        let lines: Vec<String> = {
                            let st = state.lock().await;
                            let mut out = vec!["<b>Exynos 7870 Tester Matrix</b>".to_string()];
                            for &dev in github::DEVICES {
                                out.push(format!(
                                    "<code>{:<13}</code> {}",
                                    dev,
                                    format_device_status_line(&st, dev)
                                ));
                            }
                            out
                        };
                        let _ = tg.send_message(msg.chat.id, &lines.join("\n"), None).await;
                    }
                    "/changes" => {
                        let Some(branch) = resolve_branch_alias(arg) else {
                            let _ = tg
                                .send_message(
                                    msg.chat.id,
                                    "Usage: <code>/changes &lt;twrp|ofox|pbrp|kernel&gt;</code>",
                                    None,
                                )
                                .await;
                            continue;
                        };
                        let (repo, gh_branch, title) = if branch == "kernel-24" {
                            (
                                "Exynos7870-Revived-Beta/android_kernel_samsung_exynos7870",
                                "lineage-24.0-bpf-ksu",
                                "ZephyrKernel 24 (lineage-24.0-bpf-ksu)",
                            )
                        } else {
                            ("Exynos7870-Revived-Beta/Releases", branch, branch_label(branch))
                        };
                        match gh.fetch_commits(repo, gh_branch).await {
                            Ok(commits) => {
                                let mut lines = vec![format!("🔀 <b>Latest 5 commits — {}</b>", escape_html(title))];
                                for c in commits {
                                    let sha = &c.sha[..7.min(c.sha.len())];
                                    let subj = c.commit.message.lines().next().unwrap_or("");
                                    lines.push(format!(
                                        "• <code>{}</code> {} <i>({})</i>",
                                        sha,
                                        escape_html(subj),
                                        escape_html(&c.commit.author.name)
                                    ));
                                }
                                let _ = tg.send_message(msg.chat.id, &lines.join("\n"), None).await;
                            }
                            Err(e) => {
                                let _ = tg
                                    .send_message(msg.chat.id, &format!("GitHub API error: {}", escape_html(&e.to_string())), None)
                                    .await;
                            }
                        }
                    }
                    "/status" | "/builds" => {
                        let mut lines = vec!["<b>CircleCI Latest Status</b>".to_string()];
                        let mut buttons = Vec::new();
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
                                        buttons.push(json!({
                                            "text": branch_label(branch),
                                            "url": circle.workflow_web_url(pipe.number, &wf.id)
                                        }));
                                    }
                                }
                                _ => lines.push(format!(
                                    "❓ <b>{}</b> — unavailable",
                                    escape_html(branch_label(branch))
                                )),
                            }
                        }
                        let rows: Vec<Vec<_>> = buttons.chunks(2).map(|c| c.to_vec()).collect();
                        let kb = json!({ "inline_keyboard": rows });
                        let _ = tg.send_message(msg.chat.id, &lines.join("\n"), Some(kb)).await;
                    }
                    "/releases" => {
                        match gh.fetch_releases(false).await {
                            Ok(rels) => {
                                let mut lines = vec!["<b>Latest GitHub Releases</b>".to_string()];
                                let mut rows = Vec::new();
                                for &branch in BRANCHES {
                                    let prefix = github::tag_prefix_for_branch(branch);
                                    if let Some(r) = rels.iter().find(|r| r.tag_name.starts_with(prefix)) {
                                        lines.push(format!(
                                            "📦 <b>{}</b>: <code>{}</code> ({} assets)",
                                            escape_html(branch_label(branch)),
                                            escape_html(&r.tag_name),
                                            r.assets.len()
                                        ));
                                        rows.push(vec![json!({
                                            "text": format!("📦 {}", branch_label(branch)),
                                            "url": r.html_url
                                        })]);
                                    }
                                }
                                let _ = tg
                                    .send_message(msg.chat.id, &lines.join("\n"), Some(json!({ "inline_keyboard": rows })))
                                    .await;
                            }
                            Err(e) => {
                                let _ = tg
                                    .send_message(msg.chat.id, &format!("GitHub API error: {}", escape_html(&e.to_string())), None)
                                    .await;
                            }
                        }
                    }
                    "/get" => {
                        if arg.is_empty() {
                            let _ = tg
                                .send_message(msg.chat.id, "Usage: <code>/get j7xelte</code> or <code>#sm-j710f</code>", None)
                                .await;
                        } else {
                            handle_device_lookup(tg, gh, state, msg.chat.id, arg).await;
                        }
                    }
                    "/inspect" => {
                        if let Ok(jn) = arg.parse::<u64>() {
                            match circle.failed_job_log_tail(jn, 2200).await {
                                Ok(tail) => {
                                    let _ = tg
                                        .send_message(
                                            msg.chat.id,
                                            &format!("<b>Job #{} Error Tail</b>\n<pre>{}</pre>", jn, escape_html(&tail)),
                                            None,
                                        )
                                        .await;
                                }
                                Err(e) => {
                                    let _ = tg
                                        .send_message(msg.chat.id, &format!("Inspect failed: {}", escape_html(&e.to_string())), None)
                                        .await;
                                }
                            }
                        } else {
                            let _ = tg
                                .send_message(msg.chat.id, "Usage: <code>/inspect 521</code>", None)
                                .await;
                        }
                    }
                    "/build" | "/rerun" | "/cancel" => {
                        if msg.from.as_ref().map(|u| u.id) != Some(cfg.admin_id) {
                            let _ = tg.send_message(msg.chat.id, "🔒 Admin only command.", None).await;
                            continue;
                        }
                        let Some(branch) = resolve_branch_alias(arg) else {
                            let _ = tg
                                .send_message(msg.chat.id, "Usage: <code>/build &lt;twrp|ofox|pbrp|kernel&gt;</code>", None)
                                .await;
                            continue;
                        };
                        if cmd == "/build" {
                            match circle.trigger_pipeline(branch).await {
                                Ok(t) => {
                                    let _ = tg
                                        .send_message(
                                            msg.chat.id,
                                            &format!("🚀 Triggered <b>{}</b> (Pipeline #{})", escape_html(branch_label(branch)), t.number),
                                            None,
                                        )
                                        .await;
                                }
                                Err(e) => {
                                    let _ = tg
                                        .send_message(msg.chat.id, &format!("Trigger failed: {}", escape_html(&e.to_string())), None)
                                        .await;
                                }
                            }
                        } else if let Ok(Some(pipe)) = circle.latest_pipeline(branch).await {
                            if let Ok(wfs) = circle.pipeline_workflows(&pipe.id).await {
                                if let Some(wf) = wfs.first() {
                                    if cmd == "/rerun" {
                                        let res = circle.rerun_from_failed(&wf.id).await;
                                        let out = match res {
                                            Ok(nw) => format!("🔄 Rerun started for <b>{}</b>: <code>{}</code>", escape_html(branch_label(branch)), escape_html(&nw[..8.min(nw.len())])),
                                            Err(e) => format!("Rerun failed: {}", escape_html(&e.to_string())),
                                        };
                                        let _ = tg.send_message(msg.chat.id, &out, None).await;
                                    } else {
                                        let res = circle.cancel_workflow(&wf.id).await;
                                        let out = match res {
                                            Ok(()) => format!("🛑 Cancelled <b>{}</b> (#{})", escape_html(branch_label(branch)), pipe.number),
                                            Err(e) => format!("Cancel failed: {}", escape_html(&e.to_string())),
                                        };
                                        let _ = tg.send_message(msg.chat.id, &out, None).await;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Some(cb) = upd.callback_query {
            let Some(data) = cb.data.as_deref() else {
                continue;
            };
            let target_chat = cb
                .message
                .as_ref()
                .map(|m| m.chat.id)
                .unwrap_or(cfg.chat_id);

            if let Some(dev) = data.strip_prefix("dev:") {
                let _ = tg.answer_callback(&cb.id, "", false).await;
                handle_device_lookup(tg, gh, state, target_chat, dev).await;
                continue;
            }

            if let Some(dev) = data.strip_prefix("flash:") {
                let _ = tg.answer_callback(&cb.id, "", false).await;
                let guide = format!(
                    "📖 <b>Flashing Guide for <code>{}</code></b>\n\
                     • <b>Odin (.tar)</b>: Boot Download Mode (Vol- + Home/Power) -> AP slot -> Flash (disable Auto-Reboot if booting straight to recovery).\n\
                     • <b>TWRP (.img)</b>: TWRP -> Install -> Install Image -> choose <b>Recovery</b>.\n\
                     • <b>OrangeFox / PBRP (.zip)</b>: Flash in existing TWRP/OrangeFox/PBRP or <code>adb sideload</code>.\n\
                     • <b>ZephyrKernel 24 (.zip)</b>: Flash AnyKernel3 zip (Normal / KSU / KSU+SuSFS) in recovery.",
                    escape_html(dev)
                );
                let _ = tg.send_message(target_chat, &guide, None).await;
                continue;
            }

            if let Some(rest) = data.strip_prefix("send:") {
                if let Some((dev, key)) = rest.split_once(':') {
                    let _ = tg
                        .answer_callback(&cb.id, "Preparing file upload...", false)
                        .await;
                    if let Ok(rels) = gh.fetch_releases(false).await {
                        let dls = github::device_all_downloads(&rels, dev);
                        if let Some(asset) = dls.into_iter().find(|d| d.key == key) {
                            let cached = { state.lock().await.file_cache.get(&asset.url).cloned() };
                            if let Some(cf) = cached {
                                let cap = format!(
                                    "📦 <code>{}</code>\nSHA256: <code>{}</code>",
                                    escape_html(&cf.filename),
                                    cf.sha256
                                );
                                let _ = tg.send_document_id(target_chat, &cf.file_id, &cap).await;
                            } else if let Ok(bytes_vec) = gh.download_bytes(&asset.url).await {
                                let mut hasher = Sha256::new();
                                hasher.update(&bytes_vec);
                                let sha = format!("{:x}", hasher.finalize());
                                let cap = format!(
                                    "📦 <code>{}</code>\nSHA256: <code>{}</code>",
                                    escape_html(&asset.filename),
                                    sha
                                );
                                if let Ok(sent) = tg
                                    .send_document_bytes(
                                        target_chat,
                                        asset.filename.clone(),
                                        bytes_vec,
                                        &cap,
                                    )
                                    .await
                                {
                                    if let Some(doc) = sent.document {
                                        let mut st = state.lock().await;
                                        st.file_cache.insert(
                                            asset.url,
                                            CachedFile {
                                                file_id: doc.file_id,
                                                sha256: sha,
                                                filename: asset.filename,
                                            },
                                        );
                                        st.save(&cfg.state_path);
                                    }
                                }
                            }
                        }
                    }
                }
                continue;
            }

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
                            gh.latest_release_for_branch(&tw.branch, false).await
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
                            false,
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
                "err" => {
                    let jobs = circle.workflow_jobs(wf_id).await.unwrap_or_default();
                    if let Some(fj) = jobs
                        .iter()
                        .find(|j| matches!(j.status.as_str(), "failed" | "infrastructure_fail" | "timedout"))
                    {
                        if let Some(jn) = fj.job_number {
                            let tail = circle
                                .failed_job_log_tail(jn, 2200)
                                .await
                                .unwrap_or_else(|e| format!("Failed to fetch logs: {}", e));
                            let _ = tg
                                .send_message(
                                    target_chat,
                                    &format!(
                                        "📋 <b>{} (#{})</b>\n<pre>{}</pre>",
                                        escape_html(&fj.name),
                                        jn,
                                        escape_html(&tail)
                                    ),
                                    None,
                                )
                                .await;
                            let _ = tg.answer_callback(&cb.id, "Posted error log.", false).await;
                        } else {
                            let _ = tg.answer_callback(&cb.id, "No job number.", true).await;
                        }
                    } else {
                        let _ = tg.answer_callback(&cb.id, "No failed jobs found.", true).await;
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
