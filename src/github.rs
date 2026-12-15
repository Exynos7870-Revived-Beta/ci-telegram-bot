use reqwest::Client;
use serde::Deserialize;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone)]
pub struct DeviceDownload {
    pub key: String,
    pub label: String,
    pub device: String,
    pub filename: String,
    pub size: u64,
    pub url: String,
}

#[derive(Debug, Deserialize)]
pub struct GhCommitItem {
    pub sha: String,
    pub commit: GhCommitInner,
}

#[derive(Debug, Deserialize)]
pub struct GhCommitInner {
    pub message: String,
    pub author: GhAuthor,
}

#[derive(Debug, Deserialize)]
pub struct GhAuthor {
    pub name: String,
}

pub struct GitHubClient {
    http: Client,
    token: Option<String>,
    cache: Mutex<Option<(Instant, Vec<Release>)>>,
}

impl GitHubClient {
    pub fn new(token: Option<String>) -> Self {
        Self {
            http: Client::new(),
            token,
            cache: Mutex::new(None),
        }
    }

    pub async fn fetch_releases(&self, force: bool) -> Result<Vec<Release>, reqwest::Error> {
        if !force {
            let guard = self.cache.lock().await;
            if let Some((ts, rels)) = &*guard {
                if ts.elapsed() < Duration::from_secs(60) {
                    return Ok(rels.clone());
                }
            }
        }
        let url = "https://api.github.com/repos/Exynos7870-Revived-Beta/Releases/releases?per_page=15";
        let mut req = self.http.get(url).header("User-Agent", "ci-telegram-bot/0.4");
        if let Some(tok) = &self.token {
            req = req.header("Authorization", format!("Bearer {}", tok));
        }
        let rels: Vec<Release> = req.send().await?.error_for_status()?.json().await?;
        let mut guard = self.cache.lock().await;
        *guard = Some((Instant::now(), rels.clone()));
        Ok(rels)
    }

    pub async fn latest_release_for_branch(
        &self,
        branch: &str,
        force: bool,
    ) -> Result<Option<Release>, reqwest::Error> {
        let prefix = tag_prefix_for_branch(branch);
        let rels = self.fetch_releases(force).await?;
        Ok(rels
            .into_iter()
            .find(|r| !prefix.is_empty() && r.tag_name.starts_with(prefix)))
    }

    pub async fn fetch_commits(
        &self,
        repo: &str,
        branch: &str,
    ) -> Result<Vec<GhCommitItem>, reqwest::Error> {
        let url = format!(
            "https://api.github.com/repos/{}/commits?sha={}&per_page=5",
            repo, branch
        );
        let mut req = self.http.get(url).header("User-Agent", "ci-telegram-bot/0.4");
        if let Some(tok) = &self.token {
            req = req.header("Authorization", format!("Bearer {}", tok));
        }
        req.send().await?.error_for_status()?.json().await
    }

    pub async fn download_bytes(&self, url: &str) -> Result<Vec<u8>, reqwest::Error> {
        let resp = self.http.get(url).send().await?.error_for_status()?;
        Ok(resp.bytes().await?.to_vec())
    }
}

pub const DEVICES: &[&str] = &[
    "a2corelte",
    "a3xpremiumlte",
    "a3y17lte",
    "a6lte",
    "gtactive2lte",
    "gtanotexllte",
    "gtanotexlwifi",
    "gtaxladwifi",
    "gtaxllte",
    "gtaxlwifi",
    "j5y17lte",
    "j6lte",
    "j7toplte",
    "j7velte",
    "j7xelte",
    "j7y17lte",
    "m10lte",
    "on7xelte",
    "on7xreflte",
];

pub fn resolve_device_alias(raw: &str) -> Option<&'static str> {
    let q = raw.trim().to_lowercase();
    if let Some(&exact) = DEVICES.iter().find(|&&d| d == q) {
        return Some(exact);
    }
    let clean = q.strip_prefix("sm-").unwrap_or(&q);
    match clean {
        "a260" | "a260f" | "a260g" | "a2core" => Some("a2corelte"),
        "a310" | "a310f" | "a310m" | "a310y" | "a32016" => Some("a3xpremiumlte"),
        "a320" | "a320f" | "a320fl" | "a320y" | "a3" | "a32017" => Some("a3y17lte"),
        "a600" | "a600f" | "a600fn" | "a600g" | "a6" => Some("a6lte"),
        "t395" | "active2" => Some("gtactive2lte"),
        "p580" | "note10wifi" => Some("gtanotexlwifi"),
        "p585" | "p585y" | "note10lte" => Some("gtanotexllte"),
        "t580" | "tabawifi" => Some("gtaxlwifi"),
        "t585" | "tabalte" => Some("gtaxllte"),
        "t583" | "gtaxlad" => Some("gtaxladwifi"),
        "j530" | "j530f" | "j530fm" | "j530g" | "j5pro" => Some("j5y17lte"),
        "j600" | "j600f" | "j600fn" | "j600g" | "j6" => Some("j6lte"),
        "j701" | "j701f" | "j701m" | "j7nxt" | "j7core" => Some("j7velte"),
        "j710" | "j710f" | "j710fn" | "j710gn" | "j710mn" | "j72016" => Some("j7xelte"),
        "j730" | "j730f" | "j730fm" | "j730g" | "j730gm" | "j7pro" => Some("j7y17lte"),
        "j737" | "j7top" => Some("j7toplte"),
        "m105" | "m105f" | "m105g" | "m105m" | "m10" => Some("m10lte"),
        "g610" | "g610f" | "g610m" | "g610y" | "j7prime" => Some("on7xelte"),
        "g611" | "g611f" | "g611ff" | "g611m" | "j7prime2" => Some("on7xreflte"),
        _ => None,
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if b >= KIB {
        format!("{:.0} KB", b / KIB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn tag_prefix_for_branch(branch: &str) -> &str {
    match branch {
        "main" => "twrp-3.7.1-12.0-",
        "fox_12.1" => "fox-12.1-",
        "pbrp_12.1" => "pbrp-12.1-",
        "kernel-24" => "zephyrkernel-24-",
        _ => "",
    }
}

pub fn device_downloads(release: &Release, branch: &str) -> Vec<DeviceDownload> {
    let mut out = Vec::new();
    for &dev in DEVICES {
        let found = match branch {
            "kernel-24" => release
                .assets
                .iter()
                .find(|a| a.name.contains(dev) && a.name.ends_with("-ksu-susfs.zip"))
                .or_else(|| {
                    release
                        .assets
                        .iter()
                        .find(|a| a.name.contains(dev) && a.name.ends_with(".zip"))
                }),
            _ => release
                .assets
                .iter()
                .find(|a| a.name.contains(dev) && a.name.ends_with(".zip"))
                .or_else(|| {
                    release
                        .assets
                        .iter()
                        .find(|a| a.name.contains(dev) && a.name.ends_with(".tar"))
                })
                .or_else(|| {
                    release
                        .assets
                        .iter()
                        .find(|a| a.name.contains(dev) && a.name.ends_with(".img"))
                }),
        };
        if let Some(asset) = found {
            out.push(DeviceDownload {
                key: branch.to_string(),
                label: dev.to_string(),
                device: dev.to_string(),
                filename: asset.name.clone(),
                size: asset.size,
                url: asset.browser_download_url.clone(),
            });
        }
    }
    out
}

pub fn device_all_downloads(releases: &[Release], device: &str) -> Vec<DeviceDownload> {
    let mut out = Vec::new();

    if let Some(twrp) = releases.iter().find(|r| r.tag_name.starts_with("twrp-3.7.1-12.0-")) {
        for (ext, key) in [(".img", "twrp_img"), (".tar", "twrp_tar")] {
            if let Some(a) = twrp
                .assets
                .iter()
                .find(|a| (a.name.contains(&format!("_{}.", device)) || a.name.contains(device)) && a.name.ends_with(ext))
            {
                out.push(DeviceDownload {
                    key: key.to_string(),
                    label: format!("TWRP {}", ext),
                    device: device.to_string(),
                    filename: a.name.clone(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    if let Some(fox) = releases.iter().find(|r| r.tag_name.starts_with("fox-12.1-")) {
        for (ext, key) in [(".zip", "fox_zip"), (".tar", "fox_tar")] {
            if let Some(a) = fox
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(ext))
            {
                out.push(DeviceDownload {
                    key: key.to_string(),
                    label: format!("OrangeFox {}", ext),
                    device: device.to_string(),
                    filename: a.name.clone(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    if let Some(pbrp) = releases.iter().find(|r| r.tag_name.starts_with("pbrp-12.1-")) {
        for (ext, key) in [(".zip", "pbrp_zip"), (".tar", "pbrp_tar")] {
            if let Some(a) = pbrp
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(ext))
            {
                out.push(DeviceDownload {
                    key: key.to_string(),
                    label: format!("PBRP {}", ext),
                    device: device.to_string(),
                    filename: a.name.clone(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    if let Some(kern) = releases.iter().find(|r| r.tag_name.starts_with("zephyrkernel-24-")) {
        for (suffix, key, name) in [
            ("-normal.zip", "k_norm", "Kernel Normal"),
            ("-ksu.zip", "k_ksu", "Kernel KSU"),
            ("-ksu-susfs.zip", "k_susfs", "Kernel KSU+SuSFS"),
        ] {
            if let Some(a) = kern
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(suffix))
            {
                out.push(DeviceDownload {
                    key: key.to_string(),
                    label: name.to_string(),
                    device: device.to_string(),
                    filename: a.name.clone(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    out
}

pub fn diagnose_log(text: &str) -> Vec<String> {
    let mut findings = Vec::new();
    let lower = text.to_lowercase();

    if text.contains("Partition_Size= bytes") || text.contains("Cleaning the recovery partition ()") {
        findings.push("• <b>Missing recovery partition path</b> in installer zip (use updated zip or flash <code>.img</code>/<code>.tar</code>).".to_string());
    }
    if lower.contains("invalid ramdisk length") || lower.contains("exceeds 14680064") {
        findings.push("• <b>sboot 14 MiB ramdisk limit exceeded</b>.".to_string());
    }
    if lower.contains("kernel panic") || lower.contains("unable to handle kernel") {
        findings.push("• <b>Kernel panic / oops</b> detected in log.".to_string());
    }
    if lower.contains("gr_init") || lower.contains("fbdev") {
        let fb: Vec<&str> = text
            .lines()
            .filter(|l| l.contains("gr_init") || l.contains("fb0") || l.contains("FBIO"))
            .take(2)
            .collect();
        if !fb.is_empty() {
            findings.push(format!("• <b>Display/fbdev</b>: <code>{}</code>", fb.join(" | ")));
        }
    }
    let avc_count = text.lines().filter(|l| l.contains("avc: denied")).count();
    if avc_count > 0 {
        findings.push(format!("• <b>SELinux</b>: {} <code>avc: denied</code> entries found.", avc_count));
    }
    let touch_lines: Vec<&str> = text
        .lines()
        .filter(|l| {
            l.contains("sec_touchscreen")
                || l.contains("mms_ts")
                || l.contains("sec_ts")
                || l.contains("ist30xx")
                || l.contains("fts_ts")
        })
        .take(2)
        .collect();
    if !touch_lines.is_empty() {
        findings.push(format!("• <b>Touch probe</b>: <code>{}</code>", touch_lines.join(" | ")));
    }
    let err_lines: Vec<&str> = text
        .lines()
        .filter(|l| {
            let ll = l.to_lowercase();
            ll.contains("fatal")
                || ll.contains("e:[")
                || ll.contains("failed with error")
                || ll.contains("updater process ended with error")
        })
        .take(4)
        .collect();
    if !err_lines.is_empty() {
        findings.push(format!("• <b>Errors</b>:\n<pre>{}</pre>", err_lines.join("\n")));
    }

    findings
}
