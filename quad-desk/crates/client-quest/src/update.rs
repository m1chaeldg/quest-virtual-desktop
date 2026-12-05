//! Auto-update checker for the Meta Quest 3 native OpenXR client (`quad-desk-client-quest`).
//!
//! Supports choosing between three GitHub Release channels persisted in `update_config.json`:
//! - `stable`     — Published GitHub Releases only (`v*` tags)
//! - `prerelease` — Published releases including beta / RC pre-releases
//! - `draft`      — Includes main-branch CI Draft Releases (requires GitHub PAT with `contents:read`)
//!
//! On Android / Horizon OS, HTTPS requests use the platform's built-in `java.net.HttpURLConnection`
//! via JNI so no native OpenSSL/TLS library needs to be cross-compiled for `arm64-v8a`.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const UPDATE_CONFIG_FILENAME: &str = "update_config.json";
pub const UPDATE_STATUS_FILENAME: &str = "latest_update_status.json";

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QuestUpdateChannel {
    Stable,
    Prerelease,
    Draft,
}

impl Default for QuestUpdateChannel {
    fn default() -> Self {
        Self::Stable
    }
}

impl QuestUpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
            Self::Draft => "draft",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct QuestUpdateConfig {
    /// GitHub repository in `owner/repo` format (e.g., `"myorg/quaddesk"`).
    #[serde(default)]
    pub repo: String,
    /// Release channel to track: `stable`, `prerelease`, or `draft`.
    #[serde(default)]
    pub channel: QuestUpdateChannel,
    /// When true, `android_main` checks GitHub Releases asynchronously on startup.
    #[serde(default = "default_true")]
    pub auto_check: bool,
    /// Optional GitHub Personal Access Token (required for `draft` or private repos).
    #[serde(default)]
    pub github_token: String,
    /// When true on Quest 3, automatically opens the Horizon OS browser to the release URL
    /// if a newer version is detected on the selected channel.
    #[serde(default)]
    pub open_browser_on_update: bool,
}

fn default_true() -> bool {
    true
}

impl Default for QuestUpdateConfig {
    fn default() -> Self {
        Self {
            repo: String::new(),
            channel: QuestUpdateChannel::Stable,
            auto_check: true,
            github_token: String::new(),
            open_browser_on_update: false,
        }
    }
}

impl QuestUpdateConfig {
    /// Loads `update_config.json` from `dir`, or writes a default template if missing.
    pub fn load_or_create(dir: &Path) -> Self {
        let path = dir.join(UPDATE_CONFIG_FILENAME);
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&raw) {
                return cfg;
            }
        }
        let default_cfg = Self::default();
        if let Ok(json) = serde_json::to_string_pretty(&default_cfg) {
            let _ = fs::create_dir_all(dir);
            let _ = fs::write(&path, json);
        }
        default_cfg
    }

    pub fn save_to(&self, dir: &Path) -> std::io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let path = dir.join(UPDATE_CONFIG_FILENAME);
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        fs::write(&path, json)?;
        Ok(path)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Vec<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_start_matches(['v', 'V']);
        let without_build = trimmed.split('+').next()?.trim();
        let (core, pre_part) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let mut nums = core.split('.');
        let major = nums.next()?.parse::<u64>().ok()?;
        let minor = nums.next()?.parse::<u64>().ok()?;
        let patch = match nums.next() {
            Some(p) => p.parse::<u64>().ok()?,
            None => 0,
        };
        if nums.next().is_some() {
            return None;
        }
        let prerelease = pre_part
            .map(|p| {
                p.split('.')
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        Some(Self {
            major,
            minor,
            patch,
            prerelease,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    let max_len = self.prerelease.len().max(other.prerelease.len());
                    for i in 0..max_len {
                        match (self.prerelease.get(i), other.prerelease.get(i)) {
                            (None, Some(_)) => return Ordering::Less,
                            (Some(_), None) => return Ordering::Greater,
                            (Some(a), Some(b)) if a == b => continue,
                            (Some(a), Some(b)) => {
                                return match (a.parse::<u64>(), b.parse::<u64>()) {
                                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                                    (Ok(_), Err(_)) => Ordering::Less,
                                    (Err(_), Ok(_)) => Ordering::Greater,
                                    (Err(_), Err(_)) => a.cmp(b),
                                };
                            }
                            (None, None) => break,
                        }
                    }
                    Ordering::Equal
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitHubReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GitHubRelease {
    #[serde(default)]
    pub id: u64,
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubReleaseAsset>,
}

impl GitHubRelease {
    pub fn channel_label(&self) -> &'static str {
        if self.draft {
            "draft"
        } else if self.prerelease {
            "prerelease"
        } else {
            "stable"
        }
    }

    pub fn timestamp(&self) -> &str {
        self.published_at
            .as_deref()
            .or(self.created_at.as_deref())
            .unwrap_or("")
    }

    pub fn quest_apk_asset(&self) -> Option<&GitHubReleaseAsset> {
        self.assets.iter().find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.contains("quest") && lower.ends_with(".apk")
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum QuestUpdateOutcome {
    SkippedUnconfigured,
    TokenRequiredForDraft,
    NoMatchingRelease {
        channel: QuestUpdateChannel,
    },
    UpToDate {
        current_version: String,
        latest_tag: String,
        channel: QuestUpdateChannel,
    },
    UpdateAvailable {
        current_version: String,
        latest_tag: String,
        release_kind: String,
        channel: QuestUpdateChannel,
        release_url: String,
        quest_apk_name: Option<String>,
        quest_apk_url: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Normalizes `"owner/repo"` or `"https://github.com/owner/repo.git"` into `"owner/repo"`.
pub fn normalize_repo_slug(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_start_matches("github.com/")
        .trim_end_matches(".git")
        .trim_matches('/');

    let (owner, repo) = trimmed.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    let valid_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    if owner.chars().all(valid_char) && repo.chars().all(valid_char) {
        Some(format!("{owner}/{repo}"))
    } else {
        None
    }
}

pub fn filter_releases_by_channel(
    releases: &[GitHubRelease],
    channel: QuestUpdateChannel,
) -> Vec<&GitHubRelease> {
    releases
        .iter()
        .filter(|r| match channel {
            QuestUpdateChannel::Stable => !r.draft && !r.prerelease,
            QuestUpdateChannel::Prerelease => !r.draft,
            QuestUpdateChannel::Draft => true,
        })
        .collect()
}

pub fn select_newest_release<'a>(releases: &[&'a GitHubRelease]) -> Option<&'a GitHubRelease> {
    releases.iter().copied().max_by(|a, b| {
        match (SemVer::parse(&a.tag_name), SemVer::parse(&b.tag_name)) {
            (Some(va), Some(vb)) => va
                .cmp(&vb)
                .then_with(|| a.timestamp().cmp(b.timestamp())),
            _ => a.timestamp().cmp(b.timestamp()),
        }
    })
}

pub fn is_release_newer(
    current_version: &str,
    candidate: &GitHubRelease,
    channel: QuestUpdateChannel,
) -> bool {
    if let (Some(cur), Some(cand)) = (
        SemVer::parse(current_version),
        SemVer::parse(&candidate.tag_name),
    ) {
        match cand.cmp(&cur) {
            Ordering::Greater => true,
            Ordering::Less => false,
            Ordering::Equal => channel == QuestUpdateChannel::Draft && candidate.draft,
        }
    } else {
        let cur = current_version.trim().trim_start_matches(['v', 'V']);
        let cand = candidate.tag_name.trim().trim_start_matches(['v', 'V']);
        !cand.is_empty() && cand != cur
    }
}

pub fn evaluate_releases_json(
    raw_json: &str,
    current_version: &str,
    channel: QuestUpdateChannel,
) -> QuestUpdateOutcome {
    let releases: Vec<GitHubRelease> = match serde_json::from_str(raw_json) {
        Ok(list) => list,
        Err(err) => {
            return QuestUpdateOutcome::Error {
                message: format!("Invalid GitHub Releases JSON: {err}"),
            };
        }
    };

    let matching = filter_releases_by_channel(&releases, channel);
    let Some(latest) = select_newest_release(&matching) else {
        return QuestUpdateOutcome::NoMatchingRelease { channel };
    };

    if is_release_newer(current_version, latest, channel) {
        let apk = latest.quest_apk_asset();
        QuestUpdateOutcome::UpdateAvailable {
            current_version: current_version.to_owned(),
            latest_tag: latest.tag_name.clone(),
            release_kind: latest.channel_label().to_owned(),
            channel,
            release_url: latest.html_url.clone(),
            quest_apk_name: apk.map(|a| a.name.clone()),
            quest_apk_url: apk.map(|a| a.browser_download_url.clone()),
        }
    } else {
        QuestUpdateOutcome::UpToDate {
            current_version: current_version.to_owned(),
            latest_tag: latest.tag_name.clone(),
            channel,
        }
    }
}

/// Spawns a non-blocking background update check thread on Meta Quest 3 / Android.
#[cfg(target_os = "android")]
pub fn spawn_android_update_check(app: &android_activity::AndroidApp) {
    use tracing::{info, warn};

    // Prefer app-private internal storage so update_config.json (which may hold a GitHub token)
    // is never placed on world-readable /sdcard external storage.
    let data_dir = app
        .internal_data_path()
        .or_else(|| app.external_data_path());
    let Some(data_dir) = data_dir else {
        return;
    };

    let config = QuestUpdateConfig::load_or_create(&data_dir);
    if !config.auto_check || config.repo.trim().is_empty() {
        info!(
            config_path = %data_dir.join(UPDATE_CONFIG_FILENAME).display(),
            channel = config.channel.as_str(),
            "Quest 3 auto-update idle (set `repo` in update_config.json or run update-quest.ps1)"
        );
        return;
    }

    let vm_ptr = app.vm_as_ptr() as usize;
    let activity_ptr = app.activity_as_ptr() as usize;
    let current_version = env!("CARGO_PKG_VERSION").to_owned();

    std::thread::Builder::new()
        .name("quaddesk-quest-updater".to_owned())
        .spawn(move || {
            let outcome = check_updates_android_jni(
                vm_ptr as *mut jni::sys::JavaVM,
                activity_ptr as jni::sys::jobject,
                &config,
                &current_version,
            );

            if let Ok(json) = serde_json::to_string_pretty(&outcome) {
                let _ = fs::write(data_dir.join(UPDATE_STATUS_FILENAME), json);
            }

            match &outcome {
                QuestUpdateOutcome::UpdateAvailable {
                    current_version,
                    latest_tag,
                    release_kind,
                    channel,
                    release_url,
                    quest_apk_url,
                    ..
                } => {
                    info!(
                        installed = %current_version,
                        latest = %latest_tag,
                        release_kind = %release_kind,
                        channel = channel.as_str(),
                        release_url = %release_url,
                        quest_apk_url = ?quest_apk_url,
                        "Quest 3 update available"
                    );
                    if config.open_browser_on_update {
                        let target_url = quest_apk_url
                            .as_deref()
                            .filter(|u| is_trusted_github_url(u))
                            .unwrap_or(release_url.as_str());
                        if is_trusted_github_url(target_url) {
                            let _ = open_url_in_android_browser(
                                vm_ptr as *mut jni::sys::JavaVM,
                                activity_ptr as jni::sys::jobject,
                                target_url,
                            );
                        } else {
                            warn!(url = %target_url, "Blocked opening untrusted release URL in browser");
                        }
                    }
                }
                QuestUpdateOutcome::UpToDate {
                    current_version,
                    latest_tag,
                    channel,
                } => {
                    info!(
                        installed = %current_version,
                        latest = %latest_tag,
                        channel = channel.as_str(),
                        "Quest 3 client is up to date"
                    );
                }
                QuestUpdateOutcome::TokenRequiredForDraft => {
                    warn!("Quest 3 Draft update channel requires `github_token` in update_config.json");
                }
                QuestUpdateOutcome::Error { message } => {
                    warn!(error = %message, "Quest 3 update check failed");
                }
                other => {
                    info!(outcome = ?other, "Quest 3 update check completed");
                }
            }
        })
        .ok();
}

#[cfg(target_os = "android")]
fn check_updates_android_jni(
    vm_ptr: *mut jni::sys::JavaVM,
    _activity: jni::sys::jobject,
    config: &QuestUpdateConfig,
    current_version: &str,
) -> QuestUpdateOutcome {
    let Some(repo_slug) = normalize_repo_slug(&config.repo) else {
        return QuestUpdateOutcome::SkippedUnconfigured;
    };
    let clean_token = config.github_token.trim();
    if config.channel == QuestUpdateChannel::Draft && clean_token.is_empty() {
        return QuestUpdateOutcome::TokenRequiredForDraft;
    }

    let url = format!("https://api.github.com/repos/{repo_slug}/releases?per_page=30");
    match fetch_https_json_via_jni(vm_ptr, &url, current_version, clean_token) {
        Ok((status, body)) if (200..300).contains(&status) => {
            evaluate_releases_json(&body, current_version, config.channel)
        }
        Ok((status, _)) => QuestUpdateOutcome::Error {
            message: format!("GitHub Releases API returned HTTP {status} for {repo_slug}"),
        },
        Err(err) => QuestUpdateOutcome::Error { message: err },
    }
}

#[cfg(target_os = "android")]
fn fetch_https_json_via_jni(
    vm_ptr: *mut jni::sys::JavaVM,
    url_str: &str,
    current_version: &str,
    token: &str,
) -> Result<(i32, String), String> {
    use jni::objects::{JObject, JValue};
    use jni::JavaVM;

    let vm = unsafe { JavaVM::from_raw(vm_ptr) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;

    let j_url_str = env.new_string(url_str).map_err(|e| e.to_string())?;
    let url_obj = env
        .new_object(
            "java/net/URL",
            "(Ljava/lang/String;)V",
            &[JValue::Object(&j_url_str)],
        )
        .map_err(|e| e.to_string())?;

    let conn = env
        .call_method(&url_obj, "openConnection", "()Ljava/net/URLConnection;", &[])
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    let set_header = |env: &mut jni::JNIEnv, conn: &JObject, k: &str, v: &str| -> Result<(), String> {
        let jk = env.new_string(k).map_err(|e| e.to_string())?;
        let jv = env.new_string(v).map_err(|e| e.to_string())?;
        env.call_method(
            conn,
            "setRequestProperty",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&jk), JValue::Object(&jv)],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    };

    env.call_method(&conn, "setConnectTimeout", "(I)V", &[JValue::Int(10_000)])
        .map_err(|e| e.to_string())?;
    env.call_method(&conn, "setReadTimeout", "(I)V", &[JValue::Int(15_000)])
        .map_err(|e| e.to_string())?;

    set_header(&mut env, &conn, "Accept", "application/vnd.github+json")?;
    set_header(&mut env, &conn, "X-GitHub-Api-Version", "2022-11-28")?;
    set_header(
        &mut env,
        &conn,
        "User-Agent",
        &format!("QuadDesk-Quest3/{current_version}"),
    )?;
    if !token.is_empty() {
        set_header(&mut env, &conn, "Authorization", &format!("Bearer {token}"))?;
    }

    let status = env
        .call_method(&conn, "getResponseCode", "()I", &[])
        .map_err(|e| e.to_string())?
        .i()
        .map_err(|e| e.to_string())?;

    const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
    let content_len = env
        .call_method(&conn, "getContentLengthLong", "()J", &[])
        .ok()
        .and_then(|v| v.j().ok())
        .unwrap_or(-1);
    if content_len > MAX_RESPONSE_BYTES as i64 {
        let _ = env.call_method(&conn, "disconnect", "()V", &[]);
        return Err("GitHub Releases API response exceeded 2 MiB safety limit".to_string());
    }

    let body = if (200..300).contains(&status) {
        let stream = env
            .call_method(&conn, "getInputStream", "()Ljava/io/InputStream;", &[])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let jbuf = env.new_byte_array(8192).map_err(|e| e.to_string())?;
        let mut bytes: Vec<u8> = Vec::new();
        let mut scratch = [0i8; 8192];
        loop {
            let n = env
                .call_method(&stream, "read", "([B)I", &[JValue::Object(&jbuf)])
                .map_err(|e| e.to_string())?
                .i()
                .map_err(|e| e.to_string())?;
            if n <= 0 {
                break;
            }
            let n_usize = n as usize;
            let allowed = (MAX_RESPONSE_BYTES.saturating_sub(bytes.len())).min(n_usize);
            if allowed > 0 {
                env.get_byte_array_region(&jbuf, 0, &mut scratch[..allowed])
                    .map_err(|e| e.to_string())?;
                bytes.extend(scratch[..allowed].iter().map(|&b| b as u8));
            }
            if bytes.len() >= MAX_RESPONSE_BYTES {
                break;
            }
        }
        let _ = env.call_method(&stream, "close", "()V", &[]);
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        String::new()
    };

    let _ = env.call_method(&conn, "disconnect", "()V", &[]);
    Ok((status, body))
}

/// Ensures release/APK URLs only point to trusted GitHub HTTPS hosts without userinfo spoofing.
pub fn is_trusted_github_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com" | "objects.githubusercontent.com" | "release-assets.githubusercontent.com"
    )
}

#[cfg(target_os = "android")]
fn open_url_in_android_browser(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    url: &str,
) -> Result<(), String> {
    use jni::objects::{JObject, JValue};
    use jni::JavaVM;

    let vm = unsafe { JavaVM::from_raw(vm_ptr) }.map_err(|e| e.to_string())?;
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;

    let action = env
        .new_string("android.intent.action.VIEW")
        .map_err(|e| e.to_string())?;
    let j_url = env.new_string(url).map_err(|e| e.to_string())?;
    let uri = env
        .call_static_method(
            "android/net/Uri",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[JValue::Object(&j_url)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())?;

    let intent = env
        .new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action), JValue::Object(&uri)],
        )
        .map_err(|e| e.to_string())?;

    // Intent.FLAG_ACTIVITY_NEW_TASK = 0x10000000
    let _ = env.call_method(
        &intent,
        "addFlags",
        "(I)Landroid/content/Intent;",
        &[JValue::Int(0x1000_0000)],
    );

    let activity = unsafe { JObject::from_raw(activity_ptr) };
    env.call_method(
        &activity,
        "startActivity",
        "(Landroid/content/Intent;)V",
        &[JValue::Object(&intent)],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RELEASES_JSON: &str = r#"[
      {
        "id": 1,
        "tag_name": "v0.1.5",
        "name": "QuadDesk v0.1.5",
        "html_url": "https://github.com/myorg/quaddesk/releases/tag/v0.1.5",
        "draft": false,
        "prerelease": false,
        "published_at": "2026-12-01T10:00:00Z",
        "assets": [
          {
            "name": "QuadDesk-Quest3-arm64-0.1.5.apk",
            "browser_download_url": "https://github.com/myorg/quaddesk/releases/download/v0.1.5/QuadDesk-Quest3-arm64-0.1.5.apk",
            "size": 12000000
          }
        ]
      },
      {
        "id": 2,
        "tag_name": "v0.2.0-beta.2",
        "name": "QuadDesk v0.2.0-beta.2",
        "html_url": "https://github.com/myorg/quaddesk/releases/tag/v0.2.0-beta.2",
        "draft": false,
        "prerelease": true,
        "published_at": "2026-12-03T10:00:00Z",
        "assets": [
          {
            "name": "QuadDesk-Quest3-arm64-0.2.0-beta.2.apk",
            "browser_download_url": "https://github.com/myorg/quaddesk/releases/download/v0.2.0-beta.2/QuadDesk-Quest3-arm64-0.2.0-beta.2.apk",
            "size": 12500000
          }
        ]
      },
      {
        "id": 3,
        "tag_name": "v0.2.0",
        "name": "QuadDesk v0.2.0 (Draft)",
        "html_url": "https://github.com/myorg/quaddesk/releases/tag/v0.2.0",
        "draft": true,
        "prerelease": false,
        "created_at": "2026-12-05T10:00:00Z",
        "assets": [
          {
            "name": "QuadDesk-Quest3-arm64-0.2.0-debug.apk",
            "browser_download_url": "https://github.com/myorg/quaddesk/releases/download/v0.2.0/QuadDesk-Quest3-arm64-0.2.0-debug.apk",
            "size": 12600000
          }
        ]
      }
    ]"#;

    #[test]
    fn semver_ordering_matches_semver2() {
        let a = SemVer::parse("v0.2.0-beta.2").unwrap();
        let b = SemVer::parse("v0.2.0-beta.10").unwrap();
        let c = SemVer::parse("v0.2.0").unwrap();
        assert!(a < b);
        assert!(b < c);
    }

    #[test]
    fn evaluate_channels_selects_expected_release() {
        let stable = evaluate_releases_json(SAMPLE_RELEASES_JSON, "0.1.0", QuestUpdateChannel::Stable);
        assert!(matches!(
            stable,
            QuestUpdateOutcome::UpdateAvailable {
                ref latest_tag,
                ref release_kind,
                quest_apk_name: Some(ref apk),
                ..
            } if latest_tag == "v0.1.5" && release_kind == "stable" && apk.contains("0.1.5")
        ));

        let pre = evaluate_releases_json(SAMPLE_RELEASES_JSON, "0.1.5", QuestUpdateChannel::Prerelease);
        assert!(matches!(
            pre,
            QuestUpdateOutcome::UpdateAvailable {
                ref latest_tag,
                ref release_kind,
                ..
            } if latest_tag == "v0.2.0-beta.2" && release_kind == "prerelease"
        ));

        let draft = evaluate_releases_json(SAMPLE_RELEASES_JSON, "0.2.0-beta.2", QuestUpdateChannel::Draft);
        assert!(matches!(
            draft,
            QuestUpdateOutcome::UpdateAvailable {
                ref latest_tag,
                ref release_kind,
                ..
            } if latest_tag == "v0.2.0" && release_kind == "draft"
        ));

        let up_to_date = evaluate_releases_json(SAMPLE_RELEASES_JSON, "0.1.5", QuestUpdateChannel::Stable);
        assert!(matches!(up_to_date, QuestUpdateOutcome::UpToDate { .. }));
    }

    #[test]
    fn normalize_repo_slug_handles_urls_and_slugs() {
        assert_eq!(
            normalize_repo_slug("https://github.com/myorg/quaddesk.git").as_deref(),
            Some("myorg/quaddesk")
        );
        assert_eq!(normalize_repo_slug("myorg/quaddesk").as_deref(), Some("myorg/quaddesk"));
        assert_eq!(normalize_repo_slug("invalid repo"), None);
    }
}
