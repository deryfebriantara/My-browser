//! Logika murni untuk memeriksa pembaruan Nesaia dari GitHub Releases:
//! parsing SemVer, pemilihan aset rilis, validasi host HTTPS, dan verifikasi
//! checksum SHA-256 tanpa dependensi macOS.

use serde::Deserialize;
use std::fmt;
use url::Url;

pub const GITHUB_OWNER: &str = "deryfebriantara";
pub const GITHUB_REPO: &str = "nesaia";
pub const LATEST_RELEASE_API_URL: &str = "https://api.github.com/repos/deryfebriantara/nesaia/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/deryfebriantara/nesaia/releases";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
pub const ARCH_SUFFIX: &str = "macos-arm64";
pub const BUNDLE_ID: &str = "app.nesaia.browser";

const ALLOWED_HOSTS: [&str; 4] =
    ["github.com", "api.github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// Versi SemVer stabil (`MAJOR.MINOR.PATCH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    pub const fn new(major: u64, minor: u64, patch: u64) -> Self {
        Self { major, minor, patch }
    }

    /// Mengurai versi stabil (`0.7.0` atau `v0.7.0`). Menolak prerelease/build
    /// metadata dan format yang tidak persis tiga angka.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
        let mut parts = s.split('.');
        let major = parse_num(parts.next()?)?;
        let minor = parse_num(parts.next()?)?;
        let patch = parse_num(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch })
    }
}

fn parse_num(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Nama arsip `.zip` standar yang dihasilkan `scripts/package.sh`.
pub fn expected_zip_name(version: Version) -> String {
    format!("Nesaia-{version}-{ARCH_SUFFIX}.zip")
}

/// Hanya izinkan URL HTTPS dari host resmi GitHub Releases.
pub fn is_allowed_release_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw) else { return false };
    if url.scheme() != "https" {
        return false;
    }
    url.host_str().is_some_and(|host| ALLOWED_HOSTS.iter().any(|allowed| host.eq_ignore_ascii_case(allowed)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: Version,
    pub tag: String,
    pub html_url: String,
    pub notes: String,
    pub zip_name: String,
    pub zip_url: String,
    pub checksums_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    UpToDate { current: Version, latest: Version },
    Available(ReleaseInfo),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    InvalidJson(String),
    NotStableRelease,
    InvalidVersion(String),
    MissingAsset(String),
    UntrustedUrl(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(msg) => write!(f, "Invalid release response: {msg}"),
            Self::NotStableRelease => write!(f, "Latest release is a draft or prerelease"),
            Self::InvalidVersion(tag) => write!(f, "Unrecognized version tag: {tag}"),
            Self::MissingAsset(name) => write!(f, "Release is missing required asset: {name}"),
            Self::UntrustedUrl(url) => write!(f, "Refused untrusted download URL: {url}"),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

/// Mem-parse respons JSON `/releases/latest` dan membandingkannya dengan `current`.
pub fn parse_latest_release(json: &str, current: Version) -> Result<UpdateCheck, UpdateError> {
    let rel: GithubRelease = serde_json::from_str(json).map_err(|e| UpdateError::InvalidJson(e.to_string()))?;
    if rel.draft || rel.prerelease {
        return Err(UpdateError::NotStableRelease);
    }
    let latest = Version::parse(&rel.tag_name).ok_or_else(|| UpdateError::InvalidVersion(rel.tag_name.clone()))?;
    if latest <= current {
        return Ok(UpdateCheck::UpToDate { current, latest });
    }
    if !is_allowed_release_url(&rel.html_url) {
        return Err(UpdateError::UntrustedUrl(rel.html_url));
    }

    let zip_name = expected_zip_name(latest);
    let zip_asset =
        rel.assets.iter().find(|a| a.name == zip_name).ok_or_else(|| UpdateError::MissingAsset(zip_name.clone()))?;
    if !is_allowed_release_url(&zip_asset.browser_download_url) {
        return Err(UpdateError::UntrustedUrl(zip_asset.browser_download_url.clone()));
    }

    let sums_asset = rel
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_ASSET_NAME)
        .ok_or_else(|| UpdateError::MissingAsset(CHECKSUMS_ASSET_NAME.to_string()))?;
    if !is_allowed_release_url(&sums_asset.browser_download_url) {
        return Err(UpdateError::UntrustedUrl(sums_asset.browser_download_url.clone()));
    }

    let notes = format_release_notes(rel.body.as_deref().unwrap_or(""), 420);
    Ok(UpdateCheck::Available(ReleaseInfo {
        version: latest,
        tag: rel.tag_name,
        html_url: rel.html_url,
        notes,
        zip_name,
        zip_url: zip_asset.browser_download_url.clone(),
        checksums_url: sums_asset.browser_download_url.clone(),
    }))
}

pub fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Mencari digest SHA-256 (64 karakter hex huruf kecil) untuk `filename`
/// dalam isi berkas `SHA256SUMS.txt` format `shasum -a 256`.
pub fn find_sha256(checksums_text: &str, filename: &str) -> Option<String> {
    for raw_line in checksums_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split_idx) = line.find(|c: char| c.is_ascii_whitespace()) else { continue };
        let (digest, rest) = line.split_at(split_idx);
        if !is_valid_sha256_hex(digest) {
            continue;
        }
        let name = rest.trim_start().trim_start_matches('*');
        let name = name.strip_prefix("./").unwrap_or(name);
        if name == filename {
            return Some(digest.to_ascii_lowercase());
        }
    }
    None
}

/// Memverifikasi kecocokan dua digest SHA-256 hex (64 karakter, tidak peka huruf besar/kecil).
pub fn verify_sha256(expected_hex: &str, actual_hex: &str) -> bool {
    let expected = expected_hex.trim();
    let actual = actual_hex.trim();
    is_valid_sha256_hex(expected) && is_valid_sha256_hex(actual) && expected.eq_ignore_ascii_case(actual)
}

/// Mengurai keluaran `/usr/bin/shasum -a 256 <file>` dan mengambil 64 karakter hex di depan.
pub fn parse_shasum_output(stdout: &str) -> Option<String> {
    let token = stdout.split_whitespace().next()?;
    is_valid_sha256_hex(token).then(|| token.to_ascii_lowercase())
}

/// Meringkas markdown catatan rilis agar nyaman dibaca di sheet dialog native.
pub fn format_release_notes(body: &str, max_chars: usize) -> String {
    let mut lines = Vec::new();
    let mut prev_blank = true;
    for raw in body.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                lines.push(String::new());
                prev_blank = true;
            }
            continue;
        }
        prev_blank = false;
        let cleaned = trimmed.trim_start_matches('#').trim();
        if !cleaned.is_empty() {
            lines.push(cleaned.to_string());
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let joined = lines.join("\n");
    if max_chars == 0 {
        return String::new();
    }
    if joined.chars().count() <= max_chars {
        return joined;
    }
    let truncated: String = joined.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{}…", truncated.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_release_json(tag: &str, draft: bool, prerelease: bool, include_sums: bool) -> String {
        let ver = tag.strip_prefix('v').unwrap_or(tag);
        let sums_asset = if include_sums {
            format!(
                r#", {{
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/deryfebriantara/nesaia/releases/download/{tag}/SHA256SUMS.txt"
            }}"#
            )
        } else {
            String::new()
        };
        format!(
            r###"{{
                "tag_name": "{tag}",
                "draft": {draft},
                "prerelease": {prerelease},
                "html_url": "https://github.com/deryfebriantara/nesaia/releases/tag/{tag}",
                "body": "## What's New\n\n- Ask Claude Agent Mode\n- Built-in updater",
                "assets": [
                    {{
                        "name": "Nesaia-{ver}-macos-arm64.dmg",
                        "browser_download_url": "https://github.com/deryfebriantara/nesaia/releases/download/{tag}/Nesaia-{ver}-macos-arm64.dmg"
                    }},
                    {{
                        "name": "Nesaia-{ver}-macos-arm64.zip",
                        "browser_download_url": "https://github.com/deryfebriantara/nesaia/releases/download/{tag}/Nesaia-{ver}-macos-arm64.zip"
                    }}{sums_asset}
                ]
            }}"###
        )
    }

    #[test]
    fn version_parse_and_ordering() {
        assert_eq!(Version::parse("0.6.0"), Some(Version::new(0, 6, 0)));
        assert_eq!(Version::parse("v0.7.0"), Some(Version::new(0, 7, 0)));
        assert_eq!(Version::parse(" V1.12.3 "), Some(Version::new(1, 12, 3)));
        assert!(Version::parse("0.10.0").unwrap() > Version::parse("0.9.9").unwrap());
        assert!(Version::parse("1.0.0").unwrap() > Version::parse("0.99.99").unwrap());

        assert_eq!(Version::parse("0.7.0-rc.1"), None);
        assert_eq!(Version::parse("0.7.0+build1"), None);
        assert_eq!(Version::parse("0.7"), None);
        assert_eq!(Version::parse("0.7.0.1"), None);
        assert_eq!(Version::parse(""), None);
        assert_eq!(Version::parse("v0.a.0"), None);
    }

    #[test]
    fn allowed_release_urls() {
        assert!(is_allowed_release_url("https://github.com/deryfebriantara/nesaia/releases/tag/v0.7.0"));
        assert!(is_allowed_release_url("https://api.github.com/repos/deryfebriantara/nesaia/releases/latest"));
        assert!(is_allowed_release_url("https://objects.githubusercontent.com/github-production-release-asset/123"));
        assert!(is_allowed_release_url("https://release-assets.githubusercontent.com/file.zip"));

        assert!(!is_allowed_release_url("http://github.com/deryfebriantara/nesaia/releases/tag/v0.7.0"));
        assert!(!is_allowed_release_url("https://raw.githubusercontent.com/user/repo/main/file.zip"));
        assert!(!is_allowed_release_url("https://evil.example.com/Nesaia-0.7.0-macos-arm64.zip"));
        assert!(!is_allowed_release_url("file:///tmp/Nesaia.zip"));
    }

    #[test]
    fn parse_latest_release_available() {
        let json = sample_release_json("v0.7.0", false, false, true);
        let check = parse_latest_release(&json, Version::new(0, 6, 0)).unwrap();
        let UpdateCheck::Available(info) = check else { panic!("expected Available") };
        assert_eq!(info.version, Version::new(0, 7, 0));
        assert_eq!(info.tag, "v0.7.0");
        assert_eq!(info.zip_name, "Nesaia-0.7.0-macos-arm64.zip");
        assert!(info.zip_url.ends_with("Nesaia-0.7.0-macos-arm64.zip"));
        assert!(info.checksums_url.ends_with("SHA256SUMS.txt"));
        assert!(info.notes.contains("Ask Claude Agent Mode"));
    }

    #[test]
    fn parse_latest_release_up_to_date_even_without_sums() {
        let json = sample_release_json("v0.6.0", false, false, false);
        let check = parse_latest_release(&json, Version::new(0, 6, 0)).unwrap();
        assert_eq!(check, UpdateCheck::UpToDate { current: Version::new(0, 6, 0), latest: Version::new(0, 6, 0) });

        let older = sample_release_json("v0.5.0", false, false, false);
        let check = parse_latest_release(&older, Version::new(0, 6, 0)).unwrap();
        assert_eq!(check, UpdateCheck::UpToDate { current: Version::new(0, 6, 0), latest: Version::new(0, 5, 0) });
    }

    #[test]
    fn parse_latest_release_rejects_draft_prerelease_missing_assets_and_untrusted_url() {
        assert_eq!(
            parse_latest_release(&sample_release_json("v0.7.0", true, false, true), Version::new(0, 6, 0)),
            Err(UpdateError::NotStableRelease)
        );
        assert_eq!(
            parse_latest_release(&sample_release_json("v0.7.0", false, true, true), Version::new(0, 6, 0)),
            Err(UpdateError::NotStableRelease)
        );
        assert_eq!(
            parse_latest_release(&sample_release_json("v0.7.0", false, false, false), Version::new(0, 6, 0)),
            Err(UpdateError::MissingAsset("SHA256SUMS.txt".into()))
        );

        let evil = sample_release_json("v0.7.0", false, false, true).replace(
            "https://github.com/deryfebriantara/nesaia/releases/download/v0.7.0/Nesaia-0.7.0-macos-arm64.zip",
            "https://evil.example/a.zip",
        );
        assert!(matches!(parse_latest_release(&evil, Version::new(0, 6, 0)), Err(UpdateError::UntrustedUrl(_))));
    }

    #[test]
    fn sha256_parsing_and_verification() {
        let hash_zip = "a".repeat(64);
        let hash_dmg = "B".repeat(64);
        let sums = format!(
            "# generated by package.sh\n{hash_dmg}  ./Nesaia-0.7.0-macos-arm64.dmg\n{hash_zip} *Nesaia-0.7.0-macos-arm64.zip\n"
        );
        assert_eq!(find_sha256(&sums, "Nesaia-0.7.0-macos-arm64.zip"), Some(hash_zip.clone()));
        assert_eq!(find_sha256(&sums, "Nesaia-0.7.0-macos-arm64.dmg"), Some("b".repeat(64)));
        assert_eq!(find_sha256(&sums, "other.zip"), None);
        let with_junk = format!("garbage-line-without-space\n{hash_zip}  Nesaia-0.7.0-macos-arm64.zip\n");
        assert_eq!(find_sha256(&with_junk, "Nesaia-0.7.0-macos-arm64.zip"), Some(hash_zip.clone()));

        assert!(verify_sha256(&hash_zip, &"A".repeat(64)));
        assert!(!verify_sha256(&hash_zip, &"c".repeat(64)));
        assert!(!verify_sha256("short", "short"));

        let stdout = format!("{hash_zip}  /tmp/Nesaia-0.7.0-macos-arm64.zip\n");
        assert_eq!(parse_shasum_output(&stdout), Some(hash_zip));
        assert_eq!(parse_shasum_output("not-a-hash  file"), None);
    }

    #[test]
    fn format_release_notes_cleans_and_truncates() {
        let raw = "## Download\n\n\n- Item 1\n- Item 2\n";
        assert_eq!(format_release_notes(raw, 100), "Download\n\n- Item 1\n- Item 2");
        let short = format_release_notes("abcdefghij", 6);
        assert_eq!(short, "abcde…");
    }
}
