use reqwest::Client;
use serde::Deserialize;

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
    pub published_at: Option<String>,
    pub assets: Vec<ReleaseAsset>,
}

#[derive(Debug, Clone)]
pub struct DeviceDownload {
    pub label: String,
    pub device: String,
    pub size: u64,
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

pub async fn fetch_releases(http: &Client) -> Result<Vec<Release>, reqwest::Error> {
    let url = "https://api.github.com/repos/Exynos7870-Revived-Beta/Releases/releases?per_page=15";
    http.get(url)
        .header("User-Agent", "ci-telegram-bot/0.2")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
}

pub async fn latest_release_for_branch(
    http: &Client,
    branch: &str,
) -> Result<Option<Release>, reqwest::Error> {
    let prefix = tag_prefix_for_branch(branch);
    let releases = fetch_releases(http).await?;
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
                label: dev.to_string(),
                device: dev.to_string(),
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
        for ext in [".img", ".tar"] {
            if let Some(a) = twrp
                .assets
                .iter()
                .find(|a| a.name.contains(&format!("_{}.", device)) || (a.name.contains(device) && a.name.ends_with(ext)))
            {
                if a.name.ends_with(ext) {
                    out.push(DeviceDownload {
                        label: format!("TWRP {}", ext),
                        device: device.to_string(),
                        size: a.size,
                        url: a.browser_download_url.clone(),
                    });
                }
            }
        }
    }

    if let Some(fox) = releases.iter().find(|r| r.tag_name.starts_with("fox-12.1-")) {
        for ext in [".zip", ".tar"] {
            if let Some(a) = fox
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(ext))
            {
                out.push(DeviceDownload {
                    label: format!("OrangeFox {}", ext),
                    device: device.to_string(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    if let Some(pbrp) = releases.iter().find(|r| r.tag_name.starts_with("pbrp-12.1-")) {
        for ext in [".zip", ".tar"] {
            if let Some(a) = pbrp
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(ext))
            {
                out.push(DeviceDownload {
                    label: format!("PBRP {}", ext),
                    device: device.to_string(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    if let Some(kern) = releases.iter().find(|r| r.tag_name.starts_with("zephyrkernel-24-")) {
        for (suffix, name) in [
            ("-normal.zip", "Kernel Normal"),
            ("-ksu.zip", "Kernel KSU"),
            ("-ksu-susfs.zip", "Kernel KSU+SuSFS"),
        ] {
            if let Some(a) = kern
                .assets
                .iter()
                .find(|a| a.name.contains(device) && a.name.ends_with(suffix))
            {
                out.push(DeviceDownload {
                    label: name.to_string(),
                    device: device.to_string(),
                    size: a.size,
                    url: a.browser_download_url.clone(),
                });
            }
        }
    }

    out
}
