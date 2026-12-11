use crate::batch::{self, OutputMode, Row, WriteAction};
use crate::compress::{self, CompressOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct JobResult {
    pub optimized_size: Option<u64>,
    pub baseline_size: Option<u64>,
    pub status: String,
    pub current_input_path: Option<PathBuf>,
}

pub fn process_job(
    row: &Row,
    mode: &OutputMode,
    opts: &CompressOptions,
    only_if_smaller: bool,
    backup_before_overwrite: bool,
) -> JobResult {
    let plan = match batch::plan_row(row, mode) {
        Ok(p) => p,
        Err(e) => {
            log::error!("plan failed for {}: {e}", row.original_path.display());
            return JobResult {
                optimized_size: None,
                baseline_size: None,
                status: format!("Error: {e}"),
                current_input_path: None,
            };
        }
    };

    let input_bytes = match std::fs::read(&plan.read_path) {
        Ok(b) => b,
        Err(e) => {
            log::error!("read failed for {}: {e}", plan.read_path.display());
            return JobResult {
                optimized_size: None,
                baseline_size: None,
                status: format!("Error: cannot read file: {e}"),
                current_input_path: None,
            };
        }
    };
    let baseline = input_bytes.len();

    let compressed = match compress::compress_png_bytes(&input_bytes, opts) {
        Ok(c) => c,
        Err(e) => {
            log::error!("compress failed for {}: {e}", plan.read_path.display());
            return JobResult {
                optimized_size: None,
                baseline_size: Some(baseline as u64),
                status: format!("Error: {e}"),
                current_input_path: None,
            };
        }
    };

    let destination_same_as_source = plan.destination == plan.read_path;
    let action = batch::decide_action_for_destination(
        compressed.output_png.len(),
        baseline,
        only_if_smaller,
        destination_same_as_source,
    );

    match action {
        WriteAction::SkipNotSmaller => {
            log::info!(
                "skipped (not smaller): {} ({} -> {} bytes)",
                plan.read_path.display(),
                baseline,
                compressed.output_png.len()
            );
            JobResult {
                optimized_size: Some(compressed.output_png.len() as u64),
                baseline_size: Some(baseline as u64),
                status: "Kept original (not smaller)".to_string(),
                current_input_path: None,
            }
        }
        WriteAction::Write => {
            if backup_before_overwrite && matches!(mode, OutputMode::Overwrite) {
                if let Some(backup_err) = maybe_create_backup(&plan.destination) {
                    log::error!("backup failed for {}: {backup_err}", plan.destination.display());
                    return JobResult {
                        optimized_size: Some(compressed.output_png.len() as u64),
                        baseline_size: Some(baseline as u64),
                        status: format!("Error: cannot create backup: {backup_err}"),
                        current_input_path: None,
                    };
                }
            }
            if let Err(e) = safe_write(&plan.destination, &compressed.output_png) {
                log::error!("write failed for {}: {e}", plan.destination.display());
                return JobResult {
                    optimized_size: Some(compressed.output_png.len() as u64),
                    baseline_size: Some(baseline as u64),
                    status: format!("Error: cannot write output: {e}"),
                    current_input_path: None,
                };
            }
            let status = format_done_status(baseline, compressed.output_png.len());
            log::info!(
                "compressed {} -> {} ({} -> {} bytes, {status})",
                plan.read_path.display(),
                plan.destination.display(),
                baseline,
                compressed.output_png.len()
            );
            JobResult {
                optimized_size: Some(compressed.output_png.len() as u64),
                baseline_size: Some(baseline as u64),
                status,
                current_input_path: Some(plan.destination),
            }
        }
    }
}

pub fn format_done_status(baseline: usize, compressed: usize) -> String {
    if baseline == 0 {
        return "Done (no size change)".to_string();
    }
    if compressed < baseline {
        "Done".to_string()
    } else if compressed > baseline {
        "Done (larger than original)".to_string()
    } else {
        "Done (no size change)".to_string()
    }
}

pub fn backup_path(destination: &Path) -> PathBuf {
    let mut name = destination.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn maybe_create_backup(destination: &Path) -> Option<String> {
    if !destination.exists() {
        return None;
    }
    let backup = backup_path(destination);
    if backup.exists() {
        return None;
    }
    match std::fs::copy(destination, &backup) {
        Ok(_) => None,
        Err(e) => Some(e.to_string()),
    }
}

pub fn safe_write(destination: &Path, bytes: &[u8]) -> Result<(), String> {
    if destination.exists() {
        let meta = std::fs::symlink_metadata(destination).map_err(|e| e.to_string())?;
        if meta.file_type().is_symlink() {
            return Err("refusing to write to symlink destination".to_string());
        }
    }
    let parent = destination
        .parent()
        .ok_or_else(|| "invalid destination".to_string())?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let base = destination
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("oopng");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = parent.join(format!(".{}.tmp.{}.{}", base, std::process::id(), nanos));
    let mut f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
    f.write_all(bytes).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, destination).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })?;
    Ok(())
}


#[cfg(test)]
mod tests {
    use super::safe_write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("oopng_pipeline_test_{name}_{}_{}", std::process::id(), nanos));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_test_png_bytes() -> Vec<u8> {
        let mut pixels: Vec<lodepng::RGBA> = Vec::with_capacity(8 * 8);
        for y in 0..8u8 {
            for x in 0..8u8 {
                let (r, g, b, a) = if (x + y) % 2 == 0 {
                    (255, 0, 0, 255)
                } else {
                    (0, 0, 255, 255)
                };
                pixels.push(lodepng::RGBA { r, g, b, a });
            }
        }
        lodepng::encode32(&pixels, 8, 8).expect("encode fixture png")
    }

    #[test]
    fn format_done_status_reports_saved_when_smaller() {
        assert_eq!(super::format_done_status(1000, 750), "Done");
    }

    #[test]
    fn format_done_status_reports_no_change_when_equal() {
        assert_eq!(super::format_done_status(1000, 1000), "Done (no size change)");
    }

    #[test]
    fn format_done_status_reports_larger_when_bigger() {
        assert_eq!(super::format_done_status(1000, 1200), "Done (larger than original)");
    }

    #[test]
    fn process_job_creates_backup_before_overwrite_when_enabled() {
        let dir = tmp_dir("backup");
        let path = dir.join("img.png");
        let mut pixels: Vec<lodepng::RGBA> = Vec::with_capacity(512 * 512);
        for y in 0..512u32 {
            for x in 0..512u32 {
                pixels.push(lodepng::RGBA { r: ((x * 13 + y * 7) % 256) as u8, g: ((x * 3 + y * 17) % 256) as u8, b: ((x * 11 + y * 5) % 256) as u8, a: 255 });
            }
        }
        let bytes = lodepng::encode32(&pixels, 512, 512).expect("encode fixture png");
        std::fs::write(&path, &bytes).unwrap();
        let original = std::fs::read(&path).unwrap();
        let row = crate::batch::Row { original_path: path.clone(), current_input_path: path.clone() };
        let opts = crate::compress::CompressOptions { colors: 8, dithering: false };
        let result = super::process_job(&row, &crate::batch::OutputMode::Overwrite, &opts, false, true);
        assert!(result.status.starts_with("Done"), "expected write, got: {}", result.status);
        let bak = dir.join("img.png.bak");
        assert!(bak.exists());
        assert_eq!(std::fs::read(&bak).unwrap(), original);
    }

    #[test]
    fn process_job_does_not_overwrite_existing_backup() {
        let dir = tmp_dir("backup_keep");
        let path = dir.join("img.png");
        let mut pixels: Vec<lodepng::RGBA> = Vec::with_capacity(512 * 512);
        for y in 0..512u32 {
            for x in 0..512u32 {
                pixels.push(lodepng::RGBA { r: ((x * 13 + y * 7) % 256) as u8, g: ((x * 3 + y * 17) % 256) as u8, b: ((x * 11 + y * 5) % 256) as u8, a: 255 });
            }
        }
        let bytes = lodepng::encode32(&pixels, 512, 512).expect("encode fixture png");
        std::fs::write(&path, &bytes).unwrap();
        let bak = dir.join("img.png.bak");
        std::fs::write(&bak, b"old backup").unwrap();
        let row = crate::batch::Row { original_path: path.clone(), current_input_path: path.clone() };
        let opts = crate::compress::CompressOptions { colors: 8, dithering: false };
        let result = super::process_job(&row, &crate::batch::OutputMode::Overwrite, &opts, false, true);
        assert!(result.status.starts_with("Done"), "expected write, got: {}", result.status);
        assert_eq!(std::fs::read(&bak).unwrap(), b"old backup");
    }

    #[test]
    fn process_job_skips_backup_when_disabled() {
        let dir = tmp_dir("backup_off");
        let path = dir.join("img.png");
        std::fs::write(&path, make_test_png_bytes()).unwrap();
        let row = crate::batch::Row { original_path: path.clone(), current_input_path: path.clone() };
        let opts = crate::compress::CompressOptions { colors: 32, dithering: false };
        let _ = super::process_job(&row, &crate::batch::OutputMode::Overwrite, &opts, false, false);
        assert!(!dir.join("img.png.bak").exists());
    }

    #[cfg(unix)]
    #[test]
    fn safe_write_refuses_symlink_destination() {
        use std::os::unix::fs::symlink;
        let dir = tmp_dir("symlink");
        let target = dir.join("target.png");
        let link = dir.join("link.png");
        std::fs::write(&target, b"old").unwrap();
        symlink(&target, &link).unwrap();
        let err = safe_write(&link, b"new").unwrap_err();
        assert!(err.contains("symlink"));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    }
}
