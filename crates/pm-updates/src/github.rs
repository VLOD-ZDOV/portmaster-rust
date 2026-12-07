//! GitHub Release update checker for Portmaster-Rust.

use serde::Deserialize;
use crate::downloader::HttpClient;
use crate::version::Version;

/// Metadata of a release returned by GitHub Releases API.
#[derive(Debug, Clone, Deserialize)]
pub struct GithubRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub html_url: String,
    pub body: Option<String>,
    pub published_at: Option<String>,
}

/// Result of checking GitHub for releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GithubCheckResult {
    UpdateAvailable {
        current: String,
        latest: String,
        release_name: String,
        html_url: String,
    },
    UpToDate {
        current: String,
    },
    Error(String),
}

/// Extracts a semantic version from an input string, either directly or by searching words.
fn extract_semver(text: &str) -> Option<Version> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    if let Ok(v) = Version::parse(text) {
        return Some(v);
    }
    for word in text.split_whitespace() {
        let cleaned = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '.');
        if let Ok(v) = Version::parse(cleaned) {
            return Some(v);
        }
    }
    None
}

fn is_valid_github_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    if name.contains('/') {
        return false;
    }
    let valid_part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    valid_part(owner) && valid_part(name)
}

/// Checks the specified GitHub repository (`owner/repo`) for the latest release.
pub fn check_github_repo_release(
    client: &dyn HttpClient,
    repo: &str,
    current_version: &str,
) -> GithubCheckResult {
    let repo = repo.trim().trim_matches('/');
    if repo.is_empty() {
        return GithubCheckResult::Error("empty GitHub repository specified".to_string());
    }
    if !is_valid_github_repo(repo) {
        return GithubCheckResult::Error("invalid GitHub repository specified".to_string());
    }

    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let bytes = match client.get(&url) {
        Ok(bytes) => bytes,
        Err(err) => {
            return GithubCheckResult::Error(format!("failed to fetch GitHub release: {err}"));
        }
    };

    let release: GithubRelease = match serde_json::from_slice(&bytes) {
        Ok(rel) => rel,
        Err(err) => {
            return GithubCheckResult::Error(format!("failed to parse GitHub release JSON: {err}"));
        }
    };

    let latest_tag = release.tag_name.trim();
    let current = current_version.trim();

    let cur_v = extract_semver(current);
    let lat_v = extract_semver(latest_tag)
        .or_else(|| release.name.as_deref().and_then(extract_semver));

    let is_newer = match (&cur_v, &lat_v) {
        (Some(c), Some(l)) => l > c,
        (None, Some(_)) => latest_tag != current && !latest_tag.is_empty() && latest_tag != "latest",
        _ => false,
    };

    if is_newer {
        let display_tag = if latest_tag == "latest" {
            lat_v
                .map(|v| format!("v{v}"))
                .unwrap_or_else(|| latest_tag.to_string())
        } else {
            latest_tag.to_string()
        };
        let html_url = if release.html_url.starts_with("https://") {
            release.html_url
        } else {
            String::new()
        };
        GithubCheckResult::UpdateAvailable {
            current: current.to_string(),
            latest: display_tag,
            release_name: release.name.unwrap_or_else(|| latest_tag.to_string()),
            html_url,
        }
    } else {
        GithubCheckResult::UpToDate {
            current: current.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockClient(Vec<u8>);
    impl HttpClient for MockClient {
        fn get(&self, _url: &str) -> std::result::Result<Vec<u8>, String> {
            Ok(self.0.clone())
        }
    }

    #[test]
    fn detects_newer_release() {
        let json = br#"{
            "tag_name": "v2.2.11",
            "name": "Portmaster v2.2.11",
            "html_url": "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/v2.2.11"
        }"#;
        let client = MockClient(json.to_vec());
        let res = check_github_repo_release(&client, "VLOD-ZDOV/portmaster-rust", "2.2.10");
        assert_eq!(
            res,
            GithubCheckResult::UpdateAvailable {
                current: "2.2.10".into(),
                latest: "v2.2.11".into(),
                release_name: "Portmaster v2.2.11".into(),
                html_url: "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/v2.2.11".into(),
            }
        );
    }

    #[test]
    fn detects_up_to_date_release() {
        let json = br#"{
            "tag_name": "v2.2.10",
            "name": "Portmaster v2.2.10",
            "html_url": "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/v2.2.10"
        }"#;
        let client = MockClient(json.to_vec());
        let res = check_github_repo_release(&client, "VLOD-ZDOV/portmaster-rust", "2.2.10");
        assert_eq!(res, GithubCheckResult::UpToDate { current: "2.2.10".into() });
    }

    #[test]
    fn ignores_latest_tag_without_semver() {
        let json = br#"{
            "tag_name": "latest",
            "name": "Portmaster Continuous Release (latest)",
            "html_url": "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/latest"
        }"#;
        let client = MockClient(json.to_vec());
        let res = check_github_repo_release(&client, "VLOD-ZDOV/portmaster-rust", "2.2.10");
        assert_eq!(res, GithubCheckResult::UpToDate { current: "2.2.10".into() });
    }

    #[test]
    fn resolves_version_from_release_name_when_tag_is_latest() {
        let json = br#"{
            "tag_name": "latest",
            "name": "Portmaster v2.2.12",
            "html_url": "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/latest"
        }"#;
        let client = MockClient(json.to_vec());
        let res = check_github_repo_release(&client, "VLOD-ZDOV/portmaster-rust", "2.2.10");
        assert_eq!(
            res,
            GithubCheckResult::UpdateAvailable {
                current: "2.2.10".into(),
                latest: "v2.2.12".into(),
                release_name: "Portmaster v2.2.12".into(),
                html_url: "https://github.com/VLOD-ZDOV/portmaster-rust/releases/tag/latest".into(),
            }
        );
    }
}
