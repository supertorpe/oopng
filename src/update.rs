//! Release checking and self-update.
//!
//! Ported/adapted from tvdocker's update module for oopng.
//! Checks GitHub releases for `supertorpe/oopng`, compares versions
//! numerically, and (when a matching asset exists) can download and
//! replace the running binary.

use anyhow::Context as _;
use std::time::Duration;

/// Repository where releases are published.
pub const REPOSITORY: &str = "https://github.com/supertorpe/oopng";

/// Human-facing releases page.
pub fn latest_release_url() -> String {
    format!("{REPOSITORY}/releases/latest")
}

/// GitHub API endpoint for the latest release.
pub fn release_api_url() -> String {
    let slug = REPOSITORY
        .strip_prefix("https://github.com/")
        .unwrap_or(REPOSITORY);
    format!("https://api.github.com/repos/{slug}/releases/latest")
}

/// Rust target triple this build is for, used to pick the release asset.
pub fn target_triple() -> &'static str {
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "musl"))]
    {
        "x86_64-unknown-linux-musl"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "linux", target_env = "gnu"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "linux", target_env = "musl"))]
    {
        "aarch64-unknown-linux-musl"
    }
    #[cfg(all(target_arch = "arm", target_os = "linux", target_env = "gnu"))]
    {
        "armv7-unknown-linux-gnueabihf"
    }
    #[cfg(all(target_arch = "x86", target_os = "linux", target_env = "gnu"))]
    {
        "i686-unknown-linux-gnu"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "macos"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "windows"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_arch = "x86", target_os = "windows"))]
    {
        "i686-pc-windows-msvc"
    }
    #[cfg(not(any(
        all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"),
        all(target_arch = "x86_64", target_os = "linux", target_env = "musl"),
        all(target_arch = "aarch64", target_os = "linux", target_env = "gnu"),
        all(target_arch = "aarch64", target_os = "linux", target_env = "musl"),
        all(target_arch = "arm", target_os = "linux", target_env = "gnu"),
        all(target_arch = "x86", target_os = "linux", target_env = "gnu"),
        all(target_arch = "x86_64", target_os = "macos"),
        all(target_arch = "aarch64", target_os = "macos"),
        all(target_arch = "x86_64", target_os = "windows"),
        all(target_arch = "x86", target_os = "windows"),
    )))]
    {
        "unknown"
    }
}

fn archive_ext() -> &'static str {
    if cfg!(target_os = "windows") {
        "zip"
    } else {
        "tar.gz"
    }
}

fn binary_names() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["oopng.exe"]
    } else {
        &["oopng"]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Tag with any leading `v` stripped.
    pub version: String,
    /// Asset URL when installable, otherwise release page URL.
    pub download_url: String,
    /// Asset URL only when this target has a downloadable archive.
    pub asset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Available(Release),
    UpToDate,
    NoReleaseYet,
}

fn parts(v: &str) -> (Vec<&str>, &str) {
    match v.split_once('-') {
        Some((nums, suffix)) => (nums.split('.').collect(), suffix),
        None => (v.split('.').collect(), ""),
    }
}

fn is_newer(candidate: &str, current: &str) -> bool {
    let (a, a_suffix) = parts(candidate);
    let (b, b_suffix) = parts(current);
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(""),
            b.get(i).copied().unwrap_or(""),
        );
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(nx), Ok(ny)) => nx.cmp(&ny),
            _ => x.cmp(y),
        };
        if ord != std::cmp::Ordering::Equal {
            return ord == std::cmp::Ordering::Greater;
        }
    }
    match (a_suffix.is_empty(), b_suffix.is_empty()) {
        (true, false) => true,
        (false, true) => false,
        _ => a_suffix > b_suffix,
    }
}

/// Parse a GitHub latest-release JSON payload into an update outcome.
pub fn release_from(current: &str, json: &serde_json::Value) -> Option<Release> {
    let tag = json
        .get("tag_name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("v0.0.0");
    let version = tag.strip_prefix('v').unwrap_or(tag);
    if !is_newer(version, current) {
        return None;
    }
    let page = json
        .get("html_url")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(REPOSITORY)
        .to_string();
    let wanted = format!("oopng_{version}_{}.{}", target_triple(), archive_ext());
    let asset = json
        .get("assets")
        .and_then(serde_json::Value::as_array)
        .and_then(|assets| {
            assets.iter().find_map(|a| {
                let same_name = a
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|n| n == wanted);
                if same_name {
                    a.get("browser_download_url")
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_string)
                } else {
                    None
                }
            })
        });
    Some(Release {
        version: version.to_string(),
        download_url: asset.clone().unwrap_or(page),
        asset,
    })
}

/// Check the configured repository for a newer release.
pub fn check_for_update(current: &str) -> anyhow::Result<Outcome> {
    check_for_update_at(&release_api_url(), current)
}

/// Check an explicit endpoint for a newer release.
pub fn check_for_update_at(url: &str, current: &str) -> anyhow::Result<Outcome> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(Duration::from_secs(5)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let resp = agent
        .get(url)
        .header("User-Agent", "oopng")
        .header("Accept", "application/vnd.github+json")
        .call()
        .with_context(|| format!("asking {url}"))?;
    let status = resp.status().as_u16();
    match status {
        204 | 404 => Ok(Outcome::NoReleaseYet),
        200 => {
            let body = resp.into_body().read_to_string()?;
            let json: serde_json::Value =
                serde_json::from_str(&body).context("reading the release payload")?;
            Ok(match release_from(current, &json) {
                Some(r) => Outcome::Available(r),
                None => Outcome::UpToDate,
            })
        }
        other => anyhow::bail!("HTTP {other} from {url}"),
    }
}

/// Find the released binary inside an extracted archive tree.
pub fn find_binary(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    for entry in std::fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        if path.is_dir() {
            if let Some(found) = find_binary(&path) {
                return Some(found);
            }
        } else if path
            .file_name()
            .is_some_and(|n| binary_names().iter().any(|want| n == *want))
        {
            return Some(path);
        }
    }
    None
}

/// Download a release asset. Retries transient failures; names URL on error.
pub fn download(url: &str) -> anyhow::Result<Vec<u8>> {
    let agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(3)))
        .timeout_global(Some(Duration::from_secs(300)))
        .http_status_as_error(false)
        .build()
        .new_agent();
    let mut last = "download failed".to_string();
    for attempt in 0..3 {
        match agent
            .get(url)
            .header("User-Agent", "oopng")
            .call()
            .map_err(|e| e.to_string())
        {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if (200..300).contains(&status) {
                    let bytes = resp.into_body().read_to_vec().map_err(|e| e.to_string());
                    match bytes {
                        Ok(bytes) => return Ok(bytes),
                        Err(e) => last = e,
                    }
                } else {
                    last = format!("HTTP {status}");
                    if status < 500 {
                        break;
                    }
                }
            }
            Err(e) => last = e,
        }
        if attempt < 2 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    anyhow::bail!("{last} — download failed after 3 attempts: {url}")
}

fn extract_archive(archive: &std::path::Path, dest: &std::path::Path) -> anyhow::Result<()> {
    let status = if archive.extension().is_some_and(|e| e == "zip") {
        std::process::Command::new("unzip")
            .args([
                "-o",
                &archive.to_string_lossy(),
                "-d",
                &dest.to_string_lossy(),
            ])
            .status()
    } else {
        std::process::Command::new("tar")
            .args([
                "-xzf",
                &archive.to_string_lossy(),
                "-C",
                &dest.to_string_lossy(),
            ])
            .status()
    }?;
    if !status.success() {
        anyhow::bail!("archive extraction failed");
    }
    Ok(())
}

/// Download and install a release asset, replacing the running binary.
pub fn perform_update(version: &str, url: &str) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("locating the running binary")?;
    perform_update_into(&exe, &std::env::temp_dir(), version, url, download)
}

/// Testable update implementation: download/extract/replace with injected fetch.
pub fn perform_update_into(
    current_exe: &std::path::Path,
    temp_root: &std::path::Path,
    version: &str,
    url: &str,
    fetch: impl Fn(&str) -> anyhow::Result<Vec<u8>>,
) -> anyhow::Result<()> {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let temp_dir = temp_root.join(format!("oopng_update_{version}_{unique}"));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir)?;
    let ext = if url.ends_with(".zip") { "zip" } else { "tar.gz" };
    let archive = temp_dir.join(format!("archive.{ext}"));

    let data = fetch(url).with_context(|| format!("downloading {url}"))?;
    std::fs::write(&archive, &data).context("staging the archive")?;
    let extracted = temp_dir.join("extracted");
    std::fs::create_dir_all(&extracted)?;
    extract_archive(&archive, &extracted).context("extracting the release archive")?;

    let binary = find_binary(&extracted)
        .ok_or_else(|| anyhow::anyhow!("oopng binary not found in the archive"))?;
    let staged = current_exe.with_extension("new");
    let _ = std::fs::remove_file(&staged);
    std::fs::copy(&binary, &staged).context("staging the new binary")?;
    std::fs::rename(&staged, current_exe).context("replacing the running binary")?;
    let _ = std::fs::remove_dir_all(&temp_dir);
    Ok(())
}

pub fn describe(current: &str, checked: &str, result: &anyhow::Result<Outcome>) -> String {
    match result {
        Ok(Outcome::Available(r)) => format!(
            "oopng {current} → {} available.\n\nDownload:\n{}\n\nChecked:\n{checked}",
            r.version, r.download_url
        ),
        Ok(Outcome::UpToDate) => format!("oopng {current} is up to date.\n\nChecked:\n{checked}"),
        Ok(Outcome::NoReleaseYet) => {
            format!("No releases are published for {REPOSITORY} yet.\n\nChecked:\n{checked}")
        }
        Err(e) => format!("Update check failed: {e:#}\n\nChecked:\n{checked}"),
    }
}

pub fn describe_error(current: &str, checked: &str, error: &str) -> String {
    format!("oopng {current}\n\nUpdate check failed: {error}\n\nChecked:\n{checked}")
}

pub fn describe_install_offer(current: &str, version: &str) -> String {
    format!(
        "oopng {current} → {version}.\n\n\
         Download and install this update now? oopng will be \
         replaced on disk and must be restarted to apply it."
    )
}

pub fn install_done_text(version: &str) -> String {
    format!("Updated to oopng {version} — restart oopng to apply")
}

pub fn install_failed_text(e: &anyhow::Error) -> String {
    format!("Update failed: {e:#}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload(tag: &str, asset: Option<&str>) -> serde_json::Value {
        let mut v = serde_json::json!({
            "tag_name": tag,
            "html_url": "https://github.com/supertorpe/oopng/releases/tag/placeholder",
            "assets": [],
        });
        if let Some(name) = asset {
            v["assets"] = serde_json::json!([
                {
                    "name": name,
                    "browser_download_url":
                        "https://github.com/supertorpe/oopng/releases/download/placeholder/x"
                }
            ]);
        }
        v
    }

    #[test]
    fn release_from_reports_a_newer_tag_and_its_matching_asset() {
        let want = format!("oopng_0.2.0_{}.{}", target_triple(), archive_ext());
        let out = release_from("0.1.0", &payload("v0.2.0", Some(&want)));
        let got = out.expect("0.2.0 > 0.1.0 is an update");
        assert_eq!(got.version, "0.2.0");
        assert!(got.download_url.contains("/releases/download/"));
        assert_eq!(got.asset, Some(got.download_url.clone()));
    }

    #[test]
    fn release_from_keeps_quiet_when_current_is_not_older() {
        assert!(release_from("0.2.0", &payload("v0.2.0", None)).is_none());
        assert!(release_from("0.3.0", &payload("v0.2.0", None)).is_none());
        assert!(release_from("0.1.0", &payload("0.2.0", None)).is_some());
    }

    #[test]
    fn release_from_reports_newer_release_without_matching_asset() {
        let got = release_from("0.1.0", &payload("v0.2.0", None)).expect("newer");
        assert_eq!(got.version, "0.2.0");
        assert!(got.download_url.contains("/releases/"));
        assert!(got.asset.is_none());
    }

    #[test]
    fn versions_compare_numerically_not_lexicographically() {
        assert!(release_from("0.9.0", &payload("v0.10.0", None)).is_some());
        assert!(release_from("0.10.0", &payload("v0.9.0", None)).is_none());
        assert!(release_from("0.9.9", &payload("v0.9.10", None)).is_some());
    }

    #[test]
    fn prerelease_is_not_newer_than_its_final_release() {
        assert!(release_from("1.0.0", &payload("v1.0.0-rc1", None)).is_none());
        assert!(release_from("1.0.0-rc1", &payload("v1.0.0", None)).is_some());
        assert!(release_from("1.0.0-rc1", &payload("v1.0.0-rc2", None)).is_some());
    }

    #[test]
    fn the_release_url_names_the_repository() {
        assert_eq!(
            latest_release_url(),
            "https://github.com/supertorpe/oopng/releases/latest"
        );
        assert_eq!(
            release_api_url(),
            "https://api.github.com/repos/supertorpe/oopng/releases/latest"
        );
    }

    #[test]
    fn target_triple_is_recognized() {
        assert_ne!(target_triple(), "unknown");
    }

    #[test]
    fn describe_reports_available_up_to_date_and_errors() {
        let rel = release_from("0.1.0", &payload("v0.2.0", None)).expect("newer");
        let text = describe("0.1.0", &latest_release_url(), &Ok(Outcome::Available(rel)));
        assert!(text.contains("0.2.0") && text.contains("0.1.0"));
        let ok = describe("0.1.0", &latest_release_url(), &Ok(Outcome::UpToDate));
        assert!(ok.contains("up to date"));
        let none = describe("0.1.0", &latest_release_url(), &Ok(Outcome::NoReleaseYet));
        assert!(none.contains("No releases"));
        let err = describe("0.1.0", &latest_release_url(), &Err(anyhow::anyhow!("DNS failed")));
        assert!(err.contains("failed") && err.contains("DNS failed"));
    }

    #[test]
    fn install_messages_name_versions() {
        let offer = describe_install_offer("0.1.0", "0.2.0");
        assert!(offer.contains("0.1.0") && offer.contains("0.2.0") && offer.contains('?'));
        let done = install_done_text("0.2.0");
        assert!(done.contains("0.2.0") && done.contains("restart"));
        let failed = install_failed_text(&anyhow::anyhow!("boom"));
        assert!(failed.contains("boom"));
    }

    #[test]
    fn an_unreachable_endpoint_is_reported_rather_than_swallowed() {
        let err = check_for_update_at("http://127.0.0.1:9/latest", "0.1.0")
            .expect_err("connection refused is an error");
        assert!(format!("{err:#}").contains("asking http://127.0.0.1:9/latest"));
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("oopng-update-{name}-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn find_binary_locates_binary_in_extracted_tree() {
        let root = scratch("nested");
        let staged = root.join("oopng_0.2.0_x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(&staged).expect("staging dir");
        std::fs::write(staged.join("oopng"), b"bin").expect("binary");
        std::fs::write(staged.join("README.md"), b"# oopng").expect("readme");
        assert_eq!(find_binary(&root).as_deref(), Some(staged.join("oopng").as_path()));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn find_binary_returns_none_when_missing() {
        let root = scratch("empty");
        std::fs::write(root.join("README.md"), b"# oopng").expect("readme");
        assert_eq!(find_binary(&root), None);
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    fn release_archive(inner: &str, binary: Option<&[u8]>) -> Vec<u8> {
        let stage = scratch(&format!("stage-{inner}"));
        let tree = stage.join(format!("oopng_9.9.9_{}", target_triple()));
        std::fs::create_dir_all(&tree).expect("staging dir");
        std::fs::write(tree.join("README.md"), inner).expect("readme");
        if let Some(bytes) = binary {
            std::fs::write(tree.join("oopng"), bytes).expect("binary");
        }
        let archive = stage.join("archive.tar.gz");
        let status = std::process::Command::new("tar")
            .args([
                "-czf",
                archive.to_str().unwrap(),
                "-C",
                stage.to_str().unwrap(),
                tree.file_name().unwrap().to_str().unwrap(),
            ])
            .status()
            .expect("tar runs");
        assert!(status.success());
        let bytes = std::fs::read(&archive).expect("archive bytes");
        std::fs::remove_dir_all(&stage).ok();
        bytes
    }

    #[cfg(unix)]
    #[test]
    fn perform_update_downloads_extracts_and_swaps_the_running_binary() {
        let root = scratch("swap");
        let exe = root.join("oopng");
        std::fs::write(&exe, b"OLD").expect("running binary");
        let bytes = release_archive("staged", Some(b"NEW"));
        perform_update_into(&exe, &root, "9.9.9", "http://example/archive.tar.gz", |_| Ok(bytes.clone())).expect("update installs");
        assert_eq!(std::fs::read(&exe).expect("exe"), b"NEW");
        let left: Vec<_> = std::fs::read_dir(&root).expect("root readable").map(|e| e.expect("entry").path()).collect();
        assert_eq!(left, vec![exe.clone()]);
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_download_leaves_the_running_binary_untouched() {
        let root = scratch("dl-fail");
        let exe = root.join("oopng");
        std::fs::write(&exe, b"OLD").expect("running binary");
        let err = perform_update_into(&exe, &root, "9.9.9", "http://example/a.tar.gz", |_| Err(anyhow::anyhow!("connection refused"))).expect_err("failed download");
        assert!(format!("{err:#}").contains("http://example/a.tar.gz"));
        assert_eq!(std::fs::read(&exe).expect("exe"), b"OLD");
        std::fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn an_archive_without_the_binary_installs_nothing() {
        let root = scratch("no-bin");
        let exe = root.join("oopng");
        std::fs::write(&exe, b"OLD").expect("running binary");
        let bytes = release_archive("readme only", None);
        let err = perform_update_into(&exe, &root, "9.9.9", "http://example/a.tar.gz", |_| Ok(bytes.clone())).expect_err("no binary");
        assert!(format!("{err:#}").contains("binary not found"));
        assert_eq!(std::fs::read(&exe).expect("exe"), b"OLD");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn download_reports_failure_rather_than_hanging() {
        let err = download("http://127.0.0.1:9/archive.tar.gz").expect_err("connection refused");
        assert!(format!("{err:#}").contains("http://127.0.0.1:9/archive.tar.gz"));
    }

    #[test]
    #[ignore = "hits the network"]
    fn live_check_against_the_repository() {
        let out = check_for_update(env!("CARGO_PKG_VERSION")).expect("request completes");
        match out {
            Outcome::Available(r) => assert!(!r.version.is_empty()),
            Outcome::UpToDate | Outcome::NoReleaseYet => {}
        }
    }
}
