use reqwest::Client;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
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
    pub device: String,
    pub url: String,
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

pub fn tag_prefix_for_branch(branch: &str) -> &str {
    match branch {
        "main" => "twrp-3.7.1-12.0-",
        "fox_12.1" => "fox-12.1-",
        "pbrp_12.1" => "pbrp-12.1-",
        "kernel-24" => "zephyrkernel-24-",
        _ => "",
    }
}

pub async fn latest_release_for_branch(
    http: &Client,
    branch: &str,
) -> Result<Option<Release>, reqwest::Error> {
    let prefix = tag_prefix_for_branch(branch);
    let url = "https://api.github.com/repos/Exynos7870-Revived-Beta/Releases/releases?per_page=10";
    let releases: Vec<Release> = http
        .get(url)
        .header("User-Agent", "ci-telegram-bot/0.1")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(releases
        .into_iter()
        .find(|r| !prefix.is_empty() && r.tag_name.starts_with(prefix)))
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
                device: dev.to_string(),
                url: asset.browser_download_url.clone(),
            });
        }
    }
    out
}
