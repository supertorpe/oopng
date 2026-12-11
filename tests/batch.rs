use oopng::batch::{
    decide_action, decide_action_for_destination, decide_write, detect_name_collision_indices,
    format_size, plan_row, OutputMode, Row, WriteAction,
};
use std::path::PathBuf;

fn row(original: &str, current: &str) -> Row {
    Row {
        original_path: PathBuf::from(original),
        current_input_path: PathBuf::from(current),
    }
}

#[test]
fn decide_write_only_if_smaller_blocks_larger_or_equal() {
    assert!(!decide_write(100, 100, true));
    assert!(!decide_write(101, 100, true));
    assert!(decide_write(99, 100, true));
}

#[test]
fn decide_write_always_writes_when_flag_off() {
    assert!(decide_write(200, 100, false));
    assert!(decide_write(100, 100, false));
}

#[test]
fn plan_row_overwrite_uses_original_path_as_destination() {
    let r = row("/a/img.png", "/tmp/out/img.png");
    let plan = plan_row(&r, &OutputMode::Overwrite).unwrap();
    assert_eq!(plan.destination, PathBuf::from("/a/img.png"));
    assert_eq!(plan.read_path, PathBuf::from("/tmp/out/img.png"));
}

#[test]
fn plan_row_save_to_folder_uses_original_filename_in_output_dir() {
    let r = row("/a/img.png", "/a/img.png");
    let plan = plan_row(&r, &OutputMode::SaveToFolder(PathBuf::from("/out"))).unwrap();
    assert_eq!(plan.destination, PathBuf::from("/out/img.png"));
    assert_eq!(plan.read_path, PathBuf::from("/a/img.png"));
}

#[test]
fn plan_row_reads_from_current_input_when_present() {
    let r = row("/a/img.png", "/out/img.png");
    let plan = plan_row(&r, &OutputMode::Overwrite).unwrap();
    assert_eq!(plan.read_path, PathBuf::from("/out/img.png"));
}

#[test]
fn name_collision_detected_for_same_filename_different_original_paths() {
    let rows = vec![row("/a/logo.png", "/a/logo.png"), row("/b/logo.png", "/b/logo.png")];
    let collisions = detect_name_collision_indices(&rows, &OutputMode::SaveToFolder(PathBuf::from("/out")));
    assert!(collisions.contains(&0));
    assert!(collisions.contains(&1));
}

#[test]
fn no_collision_for_same_original_path_duplicate_or_different_names() {
    let rows = vec![row("/a/a.png", "/a/a.png"), row("/b/b.png", "/b/b.png")];
    let collisions = detect_name_collision_indices(&rows, &OutputMode::SaveToFolder(PathBuf::from("/out")));
    assert!(collisions.is_empty());
}

#[test]
fn no_collision_in_overwrite_mode() {
    let rows = vec![row("/a/logo.png", "/a/logo.png"), row("/b/logo.png", "/b/logo.png")];
    let collisions = detect_name_collision_indices(&rows, &OutputMode::Overwrite);
    assert!(collisions.is_empty());
}

#[test]
fn format_size_formats_kb_mb() {
    assert_eq!(format_size(0), "0 B");
    assert_eq!(format_size(1024), "1.0 KB");
    assert_eq!(format_size(1536), "1.5 KB");
    assert_eq!(format_size(1024 * 1024), "1.0 MB");
}

#[test]
fn decide_action_skips_when_not_smaller_and_overwriting_same_source() {
    let action = decide_action(120, 100, true);
    assert_eq!(action, WriteAction::SkipNotSmaller);
}

#[test]
fn decide_action_writes_when_smaller() {
    let action = decide_action(80, 100, true);
    assert_eq!(action, WriteAction::Write);
}

#[test]
fn decide_action_skips_worse_copy_to_folder_when_only_if_smaller() {
    let action = decide_action(120, 100, true);
    assert_eq!(action, WriteAction::SkipNotSmaller);
}

#[test]
fn decide_action_writes_when_flag_off_even_if_larger() {
    let action = decide_action(120, 100, false);
    assert_eq!(action, WriteAction::Write);
}

#[test]
fn decide_action_for_destination_skips_same_dest_when_not_smaller_even_if_flag_off() {
    let action = decide_action_for_destination(120, 100, false, true);
    assert_eq!(action, WriteAction::SkipNotSmaller);
}

#[test]
fn decide_action_for_destination_writes_same_dest_when_smaller() {
    let action = decide_action_for_destination(80, 100, false, true);
    assert_eq!(action, WriteAction::Write);
}

#[test]
fn decide_action_for_destination_respects_flag_for_different_dest() {
    let action = decide_action_for_destination(120, 100, false, false);
    assert_eq!(action, WriteAction::Write);
}


use oopng::batch::collect_png_paths;
use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

fn tmp(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("oopng_batch_test_{name}_{nanos}"));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn collect_png_paths_recurses_and_filters_case_insensitively() {
    let root = tmp("collect");
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(root.join("a.png"), b"x").unwrap();
    fs::write(nested.join("B.PNG"), b"x").unwrap();
    fs::write(nested.join("note.txt"), b"x").unwrap();

    let got = collect_png_paths(&[root.clone()]);
    assert_eq!(got, vec![root.join("a.png"), nested.join("B.PNG")]);
}

#[test]
fn collect_png_paths_skips_symlinked_directories() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let root = tmp("collect_symlink");
        let real = root.join("real");
        fs::create_dir_all(&real).unwrap();
        fs::write(real.join("inside.png"), b"x").unwrap();
        symlink(&real, root.join("loopdir")).unwrap();

        let got = collect_png_paths(&[root.clone()]);
        assert_eq!(got, vec![real.join("inside.png")]);
    }
}


use oopng::batch::is_terminal_status;

#[test]
fn terminal_status_classification_matches_batch_messages() {
    assert!(is_terminal_status("Done (-10.0%)"));
    assert!(is_terminal_status("Kept original (not smaller)"));
    assert!(is_terminal_status("Error: not a PNG"));
    assert!(is_terminal_status("Cancelled"));
    assert!(!is_terminal_status("Ready"));
    assert!(!is_terminal_status("Queued"));
    assert!(!is_terminal_status("Compressing..."));
}

#[test]
fn terminal_status_includes_skipped() {
    assert!(oopng::batch::is_terminal_status("Skipped: not a PNG"));
}

#[test]
fn error_or_skipped_status_matches_error_and_skipped() {
    assert!(oopng::batch::is_error_or_skipped_status("Error: not a PNG"));
    assert!(oopng::batch::is_error_or_skipped_status("Skipped: not a PNG"));
    assert!(!oopng::batch::is_error_or_skipped_status("Done (saved 25.0%, 250 B)"));
}

#[test]
fn requeueable_status_matches_failed_cancelled_and_skipped() {
    assert!(oopng::batch::is_requeueable_status("Error: not a PNG"));
    assert!(oopng::batch::is_requeueable_status("Cancelled"));
    assert!(oopng::batch::is_requeueable_status("Skipped: not a PNG"));
    assert!(!oopng::batch::is_requeueable_status("Done (saved 25.0%, 250 B)"));
    assert!(!oopng::batch::is_requeueable_status("Kept original (not smaller)"));
}

#[test]
fn format_saved_bytes_reports_saved_and_negative() {
    assert_eq!(oopng::batch::format_saved_bytes(1000, Some(750)), "250 B (25.0%)");
    assert_eq!(oopng::batch::format_saved_bytes(1000, Some(1200)), "-200 B (-20.0%)");
    assert_eq!(oopng::batch::format_saved_bytes(1000, None), "-".to_string());
}
