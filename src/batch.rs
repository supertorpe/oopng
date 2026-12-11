use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputMode {
    Overwrite,
    SaveToFolder(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub original_path: PathBuf,
    pub current_input_path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowPlan {
    pub read_path: PathBuf,
    pub destination: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteAction {
    Write,
    SkipNotSmaller,
}

pub fn plan_row(row: &Row, mode: &OutputMode) -> Result<RowPlan, String> {
    let read_path = row.current_input_path.clone();
    let destination = match mode {
        OutputMode::Overwrite => row.original_path.clone(),
        OutputMode::SaveToFolder(dir) => {
            let name = row
                .original_path
                .file_name()
                .ok_or_else(|| "invalid file name".to_string())?;
            dir.join(name)
        }
    };
    Ok(RowPlan {
        read_path,
        destination,
    })
}

pub fn decide_write(compressed_len: usize, baseline_len: usize, only_if_smaller: bool) -> bool {
    if only_if_smaller {
        compressed_len < baseline_len
    } else {
        true
    }
}

pub fn decide_action(
    compressed_len: usize,
    baseline_len: usize,
    only_if_smaller: bool,
) -> WriteAction {
    if decide_write(compressed_len, baseline_len, only_if_smaller) {
        WriteAction::Write
    } else {
        WriteAction::SkipNotSmaller
    }
}

pub fn decide_action_for_destination(
    compressed_len: usize,
    baseline_len: usize,
    only_if_smaller: bool,
    destination_same_as_source: bool,
) -> WriteAction {
    let effective_only_if_smaller = only_if_smaller || destination_same_as_source;
    decide_action(compressed_len, baseline_len, effective_only_if_smaller)
}

pub fn detect_name_collision_indices(rows: &[Row], mode: &OutputMode) -> HashSet<usize> {
    let mut collisions = HashSet::new();
    let OutputMode::SaveToFolder(_) = mode else {
        return collisions;
    };

    for i in 0..rows.len() {
        for j in (i + 1)..rows.len() {
            let name_i = rows[i].original_path.file_name();
            let name_j = rows[j].original_path.file_name();
            if name_i.is_some() && name_i == name_j && rows[i].original_path != rows[j].original_path {
                collisions.insert(i);
                collisions.insert(j);
            }
        }
    }
    collisions
}

pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    if bytes >= MB as u64 {
        format!("{:.1} MB", bytes as f64 / MB)
    } else if bytes >= KB as u64 {
        format!("{:.1} KB", bytes as f64 / KB)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_saved_bytes(original: u64, optimized: Option<u64>) -> String {
    let Some(optimized) = optimized else {
        return "-".to_string();
    };
    if original == 0 {
        return "-".to_string();
    }
    let saved = original as i64 - optimized as i64;
    let pct = (saved as f64 / original as f64) * 100.0;
    if saved >= 0 {
        format!("{} ({pct:.1}%)", format_size(saved as u64))
    } else {
        format!("-{} ({pct:.1}%)", format_size((-saved) as u64))
    }
}

pub fn collect_png_paths(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        collect_png_paths_inner(root, &mut out);
    }
    out.sort();
    out.dedup();
    out
}

fn collect_png_paths_inner(path: &Path, out: &mut Vec<PathBuf>) {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return,
    };
    let ft = meta.file_type();
    if ft.is_symlink() {
        // Do not follow symlinked directories.
        match std::fs::metadata(path) {
            Ok(target) if target.is_dir() => return,
            Ok(target) if target.is_file() => {
                if is_png_path(path) {
                    out.push(path.to_path_buf());
                }
            }
            _ => return,
        }
        return;
    }
    if ft.is_file() {
        if is_png_path(path) {
            out.push(path.to_path_buf());
        }
        return;
    }
    if ft.is_dir() {
        let entries = match std::fs::read_dir(path) {
            Ok(e) => e,
            Err(_) => return,
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let m = match std::fs::symlink_metadata(&p) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let child_ft = m.file_type();
            if child_ft.is_symlink() {
                // Skip symlinked directories; include symlinked png files.
                match std::fs::metadata(&p) {
                    Ok(target) if target.is_dir() => continue,
                    Ok(target) if target.is_file() => {
                        if is_png_path(&p) {
                            out.push(p);
                        }
                    }
                    _ => continue,
                }
                continue;
            }
            if child_ft.is_dir() {
                collect_png_paths_inner(&p, out);
            } else if child_ft.is_file() && is_png_path(&p) {
                out.push(p);
            }
        }
    }
}

fn is_png_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
}

pub fn is_error_or_skipped_status(status: &str) -> bool {
    status.starts_with("Error:") || status.starts_with("Skipped:")
}

pub fn is_requeueable_status(status: &str) -> bool {
    is_error_or_skipped_status(status) || status == "Cancelled"
}

pub fn is_terminal_status(status: &str) -> bool {
    status == "Done"
        || status.starts_with("Done (")
        || status == "Kept original (not smaller)"
        || status.starts_with("Error:")
        || status.starts_with("Skipped:")
        || status == "Cancelled"
}


