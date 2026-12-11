use crate::batch::{self, OutputMode, Row};
use crate::compress::CompressOptions;
use crate::pipeline;
use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;

const MIN_COLORS: u32 = 2;
const MAX_COLORS: u32 = 256;

#[derive(Clone)]
struct RowState {
    original_path: PathBuf,
    current_input_path: PathBuf,
    original_size: u64,
    optimized_size: Option<u64>,
    status: String,
}

enum BatchMsg {
    Row {
        index: usize,
        optimized_size: Option<u64>,
        baseline_size: Option<u64>,
        status: String,
        current_input_path: Option<PathBuf>,
    },
    Finished,
}

#[derive(Clone)]
struct UpdateReleaseState {
    version: String,
    download_url: String,
    asset: Option<String>,
}

enum UpdateMsg {
    Checked {
        result: Result<crate::update::Outcome, String>,
        checked: String,
    },
    Installed {
        result: Result<String, String>,
    },
}

pub struct PngooApp {
    rows: Vec<RowState>,
    output_dir: String,
    overwrite: bool,
    only_if_smaller: bool,
    colors: u32,
    dithering: bool,
    running: bool,
    rx: Option<Receiver<BatchMsg>>,
    cancel: Option<Arc<AtomicBool>>,
    total_jobs: usize,
    processed_jobs: usize,
    ok_count: usize,
    kept_count: usize,
    error_count: usize,
    cancelled_count: usize,
    saved_bytes: u64,
    last_summary: Option<String>,
    last_error: Option<String>,
    overwrite_confirmed: bool,
    show_about: bool,
    backup_before_overwrite: bool,
    show_update: bool,
    update_checking: bool,
    update_installing: bool,
    update_rx: Option<Receiver<UpdateMsg>>,
    update_status: String,
    update_checked: String,
    update_release: Option<UpdateReleaseState>,
    update_confirm_install: bool,
}

impl Default for PngooApp {
    fn default() -> Self {
        Self::from_settings(crate::config::Settings::default())
    }
}

impl PngooApp {
    pub fn from_loaded_settings() -> Self {
        Self::from_settings(crate::config::load_settings())
    }

    fn from_settings(s: crate::config::Settings) -> Self {
        Self {
            rows: Vec::new(),
            output_dir: s.output_dir,
            overwrite: s.overwrite,
            only_if_smaller: s.only_if_smaller,
            colors: s.colors.clamp(MIN_COLORS, MAX_COLORS),
            dithering: s.dithering,
            running: false,
            rx: None,
            cancel: None,
            total_jobs: 0,
            processed_jobs: 0,
            ok_count: 0,
            kept_count: 0,
            error_count: 0,
            cancelled_count: 0,
            saved_bytes: 0,
            last_summary: None,
            last_error: None,
            overwrite_confirmed: false,
            show_about: false,
            backup_before_overwrite: s.backup_before_overwrite,
            show_update: false,
            update_checking: false,
            update_installing: false,
            update_rx: None,
            update_status: "Not checked yet.".to_string(),
            update_checked: String::new(),
            update_release: None,
            update_confirm_install: false,
        }
    }
}

impl PngooApp {
    fn add_files(&mut self, paths: Vec<PathBuf>) {
        for path in paths {
            if path.is_dir() {
                continue;
            }
            if self.rows.iter().any(|r| r.original_path == path) {
                continue;
            }
            let is_png = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"));
            if !is_png {
                let original_size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                self.rows.push(RowState {
                    original_path: path.clone(),
                    current_input_path: path,
                    original_size,
                    optimized_size: None,
                    status: "Skipped: not a PNG".to_string(),
                        });
                continue;
            }
            let (original_size, status) = match std::fs::metadata(&path) {
                Ok(m) => (m.len(), "Ready".to_string()),
                Err(e) => (0, format!("Error: cannot read metadata: {e}")),
            };
            self.rows.push(RowState {
                original_path: path.clone(),
                current_input_path: path,
                original_size,
                optimized_size: None,
                status,
            });
        }
    }

    fn ingest_dropped_files(&mut self, paths: Vec<PathBuf>) {
        if self.running || paths.is_empty() {
            return;
        }
        let mut files = Vec::new();
        let mut dir_roots = Vec::new();
        for p in paths {
            if p.is_dir() {
                dir_roots.push(p);
            } else {
                files.push(p);
            }
        }
        if !dir_roots.is_empty() {
            files.extend(batch::collect_png_paths(&dir_roots));
        }
        self.add_files(files);
    }


    fn remove_error_rows(&mut self) {
        self.rows.retain(|r| !batch::is_error_or_skipped_status(&r.status));
    }

    fn requeue_failed_rows(&mut self) {
        for r in &mut self.rows {
            if batch::is_requeueable_status(&r.status) {
                r.status = "Ready".to_string();
                r.optimized_size = None;
            }
        }
    }

    fn cancel_batch(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.store(true, Ordering::Relaxed);
            log::info!("batch cancel requested");
        }
    }

    fn prepare_batch_mode(&self) -> Result<OutputMode, String> {
        if self.overwrite {
            Ok(OutputMode::Overwrite)
        } else {
            let out = PathBuf::from(self.output_dir.trim());
            if self.output_dir.trim().is_empty() {
                return Err("Error: output directory is empty".to_string());
            }
            if let Err(e) = std::fs::create_dir_all(&out) {
                log::error!("cannot create output dir {}: {e}", out.display());
                return Err(format!("Error: cannot create output dir: {e}"));
            }
            Ok(OutputMode::SaveToFolder(out))
        }
    }

    fn preflight_summary(&self) -> String {
        let total: u64 = self.rows.iter().map(|r| r.original_size).sum();
        let errors = self
            .rows
            .iter()
            .filter(|r| r.status.starts_with("Error:"))
            .count();
        let dest = if self.overwrite {
            "Overwrite originals".to_string()
        } else if self.output_dir.trim().is_empty() {
            "Save to: (choose a folder)".to_string()
        } else {
            format!("Save to: {}", self.output_dir.trim())
        };
        let mut s = format!(
            "{} files • {} total • {dest}",
            self.rows.len(),
            batch::format_size(total)
        );
        if errors > 0 {
            s.push_str(&format!(" • {errors} with errors"));
        }
        s
    }

    fn collision_warning(&self) -> Option<String> {
        if self.overwrite {
            return None;
        }
        let row_views: Vec<Row> = self.rows.iter().map(|r| r.to_row()).collect();
        let n = batch::detect_name_collision_indices(
            &row_views,
            &OutputMode::SaveToFolder(PathBuf::from(self.output_dir.trim())),
        )
        .len();
        if n > 0 {
            Some(format!(
                "Warning: {n} files share an output filename; they will error in Save to folder mode."
            ))
        } else {
            None
        }
    }

    fn overwrite_gate_blocks(&self) -> bool {
        self.overwrite && !self.overwrite_confirmed
    }

    fn save_settings(&self) {
        let s = crate::config::Settings {
            overwrite: self.overwrite,
            only_if_smaller: self.only_if_smaller,
            colors: self.colors.clamp(MIN_COLORS, MAX_COLORS),
            dithering: self.dithering,
            output_dir: self.output_dir.clone(),
            backup_before_overwrite: self.backup_before_overwrite,
        };
        let _ = crate::config::save_settings(&s);
    }

    fn report_csv(&self) -> String {
        let mut out = String::from("source_path,original_bytes,optimized_bytes,saved_bytes,status,output_path\n");
        for r in &self.rows {
            let saved = r
                .optimized_size
                .map(|o| (r.original_size as i64 - o as i64).to_string())
                .unwrap_or_default();
            let optimized = r.optimized_size.map(|o| o.to_string()).unwrap_or_default();
            let output = if r.current_input_path != r.original_path {
                r.current_input_path.display().to_string()
            } else {
                String::new()
            };
            out.push_str(&format!(
                "{},{},{},{},{},{}\n",
                csv_escape(&r.original_path.display().to_string()),
                r.original_size,
                optimized,
                saved,
                csv_escape(&r.status),
                csv_escape(&output),
            ));
        }
        out
    }

    fn apply_safe_preset(&mut self) {
        self.overwrite = false;
        self.only_if_smaller = true;
        self.backup_before_overwrite = false;
        if self.output_dir.trim().is_empty() {
            self.output_dir = "optimized".to_string();
        }
        self.save_settings();
    }

    fn aggregate_totals_label(&self) -> String {
        let original_total: u64 = self.rows.iter().map(|r| r.original_size).sum();
        let mut optimized_total: u64 = 0;
        let mut optimized_count: usize = 0;
        for r in &self.rows {
            if let Some(opt) = r.optimized_size {
                optimized_total += opt;
                optimized_count += 1;
            }
        }
        if optimized_count == 0 {
            return format!("Original total: {}", batch::format_size(original_total));
        }
        let net_saved = original_total as i64 - optimized_total as i64;
        let saved_text = if net_saved >= 0 {
            batch::format_size(net_saved as u64)
        } else {
            format!("-{}", batch::format_size((-net_saved) as u64))
        };
        format!(
            "Original: {} • Optimized ({} files): {} • Net saved: {}",
            batch::format_size(original_total),
            optimized_count,
            batch::format_size(optimized_total),
            saved_text
        )
    }

    fn has_terminal_rows(&self) -> bool {
        self.rows.iter().any(|r| batch::is_terminal_status(&r.status))
    }

    fn has_error_rows(&self) -> bool {
        self.rows.iter().any(|r| batch::is_error_or_skipped_status(&r.status))
    }

    fn has_requeueable_rows(&self) -> bool {
        self.rows.iter().any(|r| batch::is_requeueable_status(&r.status))
    }

    fn start_update_check(&mut self, ctx: egui::Context) {
        if self.update_checking || self.update_installing {
            return;
        }
        self.show_update = true;
        self.update_checking = true;
        self.update_confirm_install = false;
        self.update_release = None;
        self.update_status = "Checking for updates...".to_string();
        self.update_checked = crate::update::release_api_url();
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::update::check_for_update(env!("CARGO_PKG_VERSION"))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(UpdateMsg::Checked {
                result,
                checked: crate::update::release_api_url(),
            });
            ctx.request_repaint();
        });
    }

    fn start_update_install(&mut self, ctx: egui::Context) {
        let Some(release) = self.update_release.clone() else { return; };
        let Some(url) = release.asset.clone() else { return; };
        if self.update_checking || self.update_installing {
            return;
        }
        self.update_installing = true;
        self.update_confirm_install = false;
        self.update_status = format!("Downloading and installing oopng {}...", release.version);
        let version = release.version.clone();
        let (tx, rx) = mpsc::channel();
        self.update_rx = Some(rx);
        std::thread::spawn(move || {
            let result = crate::update::perform_update(&version, &url)
                .map(|_| crate::update::install_done_text(&version))
                .map_err(|e| crate::update::install_failed_text(&e));
            let _ = tx.send(UpdateMsg::Installed { result });
            ctx.request_repaint();
        });
    }

    fn drain_update_messages(&mut self) {
        let mut disconnected = false;
        let mut got_message = false;
        if let Some(rx) = &self.update_rx {
            loop {
                match rx.try_recv() {
                    Ok(msg) => {
                        got_message = true;
                        match msg {
                            UpdateMsg::Checked { result, checked } => {
                                self.update_checking = false;
                                self.update_checked = checked.clone();
                                match result {
                                    Ok(outcome) => {
                                        self.update_status = crate::update::describe(
                                            env!("CARGO_PKG_VERSION"),
                                            &checked,
                                            &Ok(outcome.clone()),
                                        );
                                        match outcome {
                                            crate::update::Outcome::Available(r) => {
                                                self.update_release = Some(UpdateReleaseState {
                                                    version: r.version,
                                                    download_url: r.download_url,
                                                    asset: r.asset,
                                                });
                                            }
                                            _ => {
                                                self.update_release = None;
                                            }
                                        }
                                    }
                                    Err(e) => {
                                        self.update_release = None;
                                        self.update_status = crate::update::describe_error(
                                            env!("CARGO_PKG_VERSION"),
                                            &checked,
                                            &e,
                                        );
                                    }
                                }
                            }
                            UpdateMsg::Installed { result } => {
                                self.update_installing = false;
                                match result {
                                    Ok(msg) => {
                                        self.update_status = msg;
                                    }
                                    Err(err) => {
                                        self.update_status = err;
                                    }
                                }
                            }
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            if self.update_checking {
                self.update_checking = false;
                self.update_status = "Update check failed: worker disconnected".to_string();
            }
            if self.update_installing {
                self.update_installing = false;
                self.update_status = "Update failed: worker disconnected".to_string();
            }
            self.update_rx = None;
        } else if got_message && !self.update_checking && !self.update_installing {
            self.update_rx = None;
        }
    }

    fn start_batch(&mut self, ctx: egui::Context) {
        if self.running || self.rows.is_empty() {
            return;
        }
        if self.overwrite_gate_blocks() {
            self.last_error = Some("Confirm overwrite before compressing originals.".to_string());
            return;
        }
        self.save_settings();
        let mode = match self.prepare_batch_mode() {
            Ok(m) => m,
            Err(e) => {
                self.last_error = Some(e);
                return;
            }
        };
        self.last_error = None;

        // precompute collisions
        let row_views: Vec<Row> = self.rows.iter().map(|r| r.to_row()).collect();
        let collisions = batch::detect_name_collision_indices(&row_views, &mode);

        let opts = CompressOptions {
            colors: self.colors.clamp(MIN_COLORS, MAX_COLORS),
            dithering: self.dithering,
        };
        let only_if_smaller = self.only_if_smaller;

        let jobs: Vec<Job> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| Job {
                index: i,
                row: r.to_row(),
                skip_collision: collisions.contains(&i),
            })
            .collect();

        log::info!(
            "starting batch: {} jobs ({} collisions)",
            jobs.len(),
            collisions.len()
        );
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(cancel.clone());
        self.rx = Some(rx);
        self.running = true;
        self.total_jobs = jobs.len();
        self.processed_jobs = 0;
        self.ok_count = 0;
        self.kept_count = 0;
        self.error_count = 0;
        self.cancelled_count = 0;
        self.saved_bytes = 0;
        self.last_summary = None;
        self.last_error = None;
        for r in &mut self.rows {
            r.status = "Queued".to_string();
            r.optimized_size = None;
        }

        let jobs = Arc::new(jobs);
        let next_index = Arc::new(AtomicUsize::new(0));
        let worker_count = bounded_worker_count(
            std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        );
        let mode = Arc::new(mode);
        let opts = Arc::new(opts);
        let backup_before_overwrite = self.backup_before_overwrite;

        std::thread::spawn(move || {
            std::thread::scope(|scope| {
                for _ in 0..worker_count {
                    let tx = tx.clone();
                    let ctx = ctx.clone();
                    let cancel = cancel.clone();
                    let jobs = Arc::clone(&jobs);
                    let next_index = Arc::clone(&next_index);
                    let mode = Arc::clone(&mode);
                    let opts = Arc::clone(&opts);
                    let backup_before_overwrite = backup_before_overwrite;
                    scope.spawn(move || loop {
                        let i = next_index.fetch_add(1, Ordering::Relaxed);
                        let Some(job) = jobs.get(i) else {
                            break;
                        };
                        if job.skip_collision {
                            let _ = tx.send(BatchMsg::Row {
                                index: job.index,
                                optimized_size: None,
                                baseline_size: None,
                                status: "Error: output filename collision".to_string(),
                                current_input_path: None,
                            });
                            continue;
                        }
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let _ = tx.send(BatchMsg::Row {
                            index: job.index,
                            optimized_size: None,
                            baseline_size: None,
                            status: "Compressing...".to_string(),
                            current_input_path: None,
                        });
                        let result = pipeline::process_job(&job.row, &mode, &opts, only_if_smaller, backup_before_overwrite);
                        let _ = tx.send(BatchMsg::Row {
                            index: job.index,
                            optimized_size: result.optimized_size,
                            baseline_size: result.baseline_size,
                            status: result.status,
                            current_input_path: result.current_input_path,
                        });
                        ctx.request_repaint();
                    });
                }
            });
            let _ = tx.send(BatchMsg::Finished);
            ctx.request_repaint();
        });
    }

    fn drain_updates(&mut self) {
        let mut finished = false;
        let mut disconnected = false;
        if let Some(rx) = &self.rx {
            loop {
                match rx.try_recv() {
                    Ok(msg) => match msg {
                        BatchMsg::Row {
                            index,
                            optimized_size,
                            baseline_size,
                            status,
                            current_input_path,
                        } => {
                            if let Some(row) = self.rows.get_mut(index) {
                                if status != "Compressing..." {
                                    self.processed_jobs += 1;
                                    match classify_status(&status) {
                                        RowOutcome::Done => {
                                            self.ok_count += 1;
                                            if let (Some(base), Some(opt)) = (baseline_size, optimized_size) {
                                                self.saved_bytes += base.saturating_sub(opt);
                                            }
                                        }
                                        RowOutcome::Kept => self.kept_count += 1,
                                        RowOutcome::Error => self.error_count += 1,
                                        RowOutcome::Cancelled => self.cancelled_count += 1,
                                        RowOutcome::Other => {}
                                    }
                                }
                                row.status = status;
                                if let Some(sz) = optimized_size {
                                    row.optimized_size = Some(sz);
                                }
                                if let Some(p) = current_input_path {
                                    row.current_input_path = p;
                                }
                            }
                        }
                        BatchMsg::Finished => {
                            finished = true;
                            break;
                        }
                    },
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if finished || disconnected {
            let cancelled = self
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::Relaxed));
            if disconnected && !finished {
                log::error!("batch worker disconnected before finished");
                for row in &mut self.rows {
                    if row.status == "Queued" || row.status == "Compressing..." {
                        row.status = "Error: worker disconnected".to_string();
                        self.error_count += 1;
                        self.processed_jobs += 1;
                    }
                }
                self.last_summary = Some(format!(
                    "Disconnected: {} processed ({} optimized, {} kept, {} errors). Saved {}.",
                    self.processed_jobs,
                    self.ok_count,
                    self.kept_count,
                    self.error_count,
                    crate::batch::format_size(self.saved_bytes)
                ));
            } else {
                if cancelled {
                    log::info!("batch cancelled");
                    for row in &mut self.rows {
                        if row.status == "Queued" || row.status == "Compressing..." {
                            row.status = "Cancelled".to_string();
                            self.cancelled_count += 1;
                            self.processed_jobs += 1;
                        }
                    }
                } else {
                    log::info!("batch finished");
                }
                let mut parts = vec![format!(
                    "{} processed ({} optimized, {} kept, {} errors",
                    self.processed_jobs, self.ok_count, self.kept_count, self.error_count
                )];
                let mut summary = parts.pop().unwrap();
                if self.cancelled_count > 0 {
                    summary.push_str(&format!(", {} cancelled", self.cancelled_count));
                }
                summary.push_str(")");
                summary.push_str(&format!(", saved {}", crate::batch::format_size(self.saved_bytes)));
                if cancelled {
                    self.last_summary = Some(format!("Cancelled: {summary}"));
                } else {
                    self.last_summary = Some(format!("Done: {summary}"));
                }
            }
            self.running = false;
            self.rx = None;
            self.cancel = None;
        }
    }
}

struct Job {
    index: usize,
    row: Row,
    skip_collision: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowOutcome {
    Done,
    Kept,
    Error,
    Cancelled,
    Other,
}

fn bounded_worker_count(available: usize) -> usize {
    available.clamp(1, 8)
}

fn classify_status(status: &str) -> RowOutcome {
    if status == "Done" || status.starts_with("Done (") {
        RowOutcome::Done
    } else if status == "Kept original (not smaller)" {
        RowOutcome::Kept
    } else if status.starts_with("Error:") {
        RowOutcome::Error
    } else if status == "Cancelled" {
        RowOutcome::Cancelled
    } else {
        RowOutcome::Other
    }
}

impl RowState {
    fn to_row(&self) -> Row {
        Row {
            original_path: self.original_path.clone(),
            current_input_path: self.current_input_path.clone(),
        }
    }
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

impl eframe::App for PngooApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_updates();
        self.drain_update_messages();

        // handle dropped files
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        self.ingest_dropped_files(dropped);

        egui::TopBottomPanel::top("top").show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.add_enabled_ui(!self.running, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Add files").clicked() {
                            if let Some(files) = rfd::FileDialog::new()
                                .add_filter("PNG images", &["png"])
                                .add_filter("All files", &["*"])
                                .pick_files()
                            {
                                self.add_files(files);
                            }
                        }
                        if ui.button("Add folder...").clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let files = batch::collect_png_paths(&[dir]);
                                self.add_files(files);
                            }
                        }
                        let has_rows = !self.rows.is_empty();
                        let has_errors = self.has_error_rows();
                        let has_requeueable = self.has_requeueable_rows();
                        let has_terminal = self.has_terminal_rows();

                        if ui.add_enabled(has_errors, egui::Button::new("Remove errors")).clicked() {
                            self.remove_error_rows();
                        }
                        if ui.add_enabled(has_requeueable, egui::Button::new("Requeue failed/skipped/cancelled")).clicked() {
                            self.requeue_failed_rows();
                        }
                        if ui.add_enabled(has_terminal, egui::Button::new("Clear completed")).clicked() {
                            self.rows.retain(|r| !batch::is_terminal_status(&r.status));
                        }
                        if ui.add_enabled(has_rows, egui::Button::new("Clear list")).clicked() {
                            self.rows.clear();
                        }
                        let compress_blocked = self.overwrite_gate_blocks() || !has_rows;
                        let compress_btn = ui.add_enabled(!compress_blocked, egui::Button::new("Compress"));
                        if compress_btn.clicked() {
                            self.start_batch(ctx.clone());
                        }
                        if self.overwrite_gate_blocks() && has_rows {
                            compress_btn.on_hover_text("Confirm overwrite before compressing originals.");
                        } else if !has_rows {
                            compress_btn.on_hover_text("Add PNG files to compress.");
                        }
                    });
                });
                if ui.add_enabled(!self.update_checking && !self.update_installing, egui::Button::new("Check for updates...")).clicked() {
                    self.start_update_check(ctx.clone());
                }
                if ui.button("About").clicked() {
                    self.show_about = !self.show_about;
                }
            });
            ui.add_enabled_ui(!self.running, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Safe preset").clicked() {
                        self.apply_safe_preset();
                    }
                    let has_rows = !self.rows.is_empty();
                    if ui.add_enabled(has_rows, egui::Button::new("Copy report")).clicked() {
                        ctx.copy_text(self.report_csv());
                        self.last_summary = Some("Done: report copied to clipboard.".to_string());
                    }
                    if ui.add_enabled(has_rows, egui::Button::new("Export CSV...")).clicked() {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("CSV", &["csv"])
                            .set_file_name("oopng-report.csv")
                            .save_file()
                        {
                            match std::fs::write(&path, self.report_csv()) {
                                Ok(_) => self.last_summary = Some(format!("Done: report exported to {}", path.display())),
                                Err(e) => self.last_error = Some(format!("Error: cannot write report: {e}")),
                            }
                        }
                    }
                });
            });
        });

        egui::TopBottomPanel::bottom("bottom").show(ctx, |ui| {
            ui.add_enabled_ui(!self.running, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Output:");
                    ui.radio_value(&mut self.overwrite, true, "Overwrite originals");
                    ui.radio_value(&mut self.overwrite, false, "Save to folder");
                });
                ui.horizontal(|ui| {
                    ui.add_enabled(!self.overwrite, egui::TextEdit::singleline(&mut self.output_dir).hint_text("Output folder"));
                    if ui.add_enabled(!self.overwrite, egui::Button::new("Browse")).clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            self.output_dir = dir.display().to_string();
                        }
                    }
                });
                ui.colored_label(
                    egui::Color32::from_rgb(180, 120, 0),
                    "Lossy palette compression (2–256 colors). Metadata such as ICC/EXIF/text may be removed.",
                );
                if self.overwrite {
                    ui.checkbox(
                        &mut self.overwrite_confirmed,
                        "I understand originals may be overwritten and metadata may be removed",
                    );
                    ui.checkbox(
                        &mut self.backup_before_overwrite,
                        "Backup original before overwrite (.bak, only if missing)",
                    );
                    ui.label("Originals are never replaced by a larger file.");
                } else {
                    ui.label("Only save if smaller controls whether larger outputs are written to the output folder.");
                }
                ui.horizontal(|ui| {
                    let only_if_smaller = ui.checkbox(&mut self.only_if_smaller, "Only save if smaller");
                    if self.overwrite {
                        only_if_smaller.on_hover_text("Overwrites already skip larger files; this mainly affects Save to folder mode.");
                    } else {
                        only_if_smaller.on_hover_text("If off, Save to folder may write a larger file when the destination is different.");
                    }
                    ui.label("Colors:");
                    ui.add(egui::DragValue::new(&mut self.colors).clamp_range(MIN_COLORS..=MAX_COLORS));
                    ui.checkbox(&mut self.dithering, "Dithering");
                });
            });
            if self.running {
                let cancel_requested = self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed));
                let label = if cancel_requested {
                    format!("Cancelling… (finishing current file) {}/{} ({:.0}%)", self.processed_jobs, self.total_jobs, (self.processed_jobs as f32 / self.total_jobs.max(1) as f32) * 100.0)
                } else {
                    format!("Compressing… {}/{} ({:.0}%)", self.processed_jobs, self.total_jobs, (self.processed_jobs as f32 / self.total_jobs.max(1) as f32) * 100.0)
                };
                ui.horizontal(|ui| {
                    ui.label(label);
                    if ui.button("Cancel").clicked() {
                        self.cancel_batch();
                    }
                });
                ui.add(egui::ProgressBar::new(self.processed_jobs as f32 / self.total_jobs.max(1) as f32).show_percentage());
            } else {
                ui.label(self.preflight_summary());
                ui.label(self.aggregate_totals_label());
                if let Some(warning) = self.collision_warning() {
                    ui.colored_label(egui::Color32::from_rgb(200, 120, 0), warning);
                }
                if let Some(summary) = &self.last_summary {
                    ui.label(format!("Last run: {summary}"));
                }
            }
            if self.overwrite_gate_blocks() && !self.running {
                ui.colored_label(egui::Color32::from_rgb(200, 120, 0), "Confirm overwrite before compressing originals.");
            }
            if let Some(err) = &self.last_error {
                ui.colored_label(egui::Color32::RED, err);
            }
        });

        if self.show_update {
            let mut open = self.show_update;
            egui::Window::new("Updates")
                .open(&mut open)
                .resizable(true)
                .default_width(520.0)
                .show(ctx, |ui| {
                    ui.label(format!("Current version: v{}", env!("CARGO_PKG_VERSION")));
                    ui.label("Repository: https://github.com/supertorpe/oopng");
                    ui.separator();
                    if self.update_checking {
                        ui.label("Checking for updates...");
                    } else if self.update_installing {
                        ui.label("Installing update...");
                    }
                    ui.add(egui::Label::new(self.update_status.clone()).wrap(true));
                    if !self.update_checked.is_empty() {
                        ui.add_space(4.0);
                        ui.small(format!("Checked: {}", self.update_checked));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(!self.update_checking && !self.update_installing, egui::Button::new("Check again")).clicked() {
                            self.start_update_check(ctx.clone());
                        }
                        let can_install = self
                            .update_release
                            .as_ref()
                            .is_some_and(|r| r.asset.is_some())
                            && !self.update_checking
                            && !self.update_installing;
                        if ui.add_enabled(can_install, egui::Button::new("Install update")).clicked() {
                            self.update_confirm_install = true;
                        }
                        if let Some(release) = &self.update_release {
                            ui.hyperlink_to("Open release page", release.download_url.clone());
                        } else {
                            ui.hyperlink_to("Open releases", crate::update::latest_release_url());
                        }
                    });
                    if self.update_confirm_install {
                        if let Some(release) = &self.update_release {
                            ui.add_space(8.0);
                            ui.colored_label(egui::Color32::from_rgb(200, 120, 0), crate::update::describe_install_offer(env!("CARGO_PKG_VERSION"), &release.version));
                            ui.horizontal(|ui| {
                                if ui.add_enabled(!self.update_installing, egui::Button::new("Yes, install and replace")).clicked() {
                                    self.start_update_install(ctx.clone());
                                }
                                if ui.button("Cancel").clicked() {
                                    self.update_confirm_install = false;
                                }
                            });
                        } else {
                            self.update_confirm_install = false;
                        }
                    }
                    ui.add_space(6.0);
                    ui.small("Self-install downloads the matching release asset and replaces the running binary. Restart oopng after a successful install.");
                });
            self.show_update = open;
        }

        if self.show_about {
            egui::Window::new("About oopng")
                .open(&mut self.show_about)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.label(format!("oopng v{}", env!("CARGO_PKG_VERSION")));
                    ui.label("License: GPL-3.0-or-later");
                    ui.separator();
                    ui.label("PNG-only batch compression using imagequant + lodepng.");
                    ui.label("Compression is lossy and may remove metadata (ICC/EXIF/text).");
                    ui.label("Overwrite mode never replaces an original with a larger file.");
                    ui.label("Use \"Only save if smaller\" to control larger outputs in Save to folder mode.");
                });
        }

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::both().auto_shrink([false, false]).show(ui, |ui| {
                let total = ui.available_width();
                let file_w = (total - 90.0 - 90.0 - 130.0 - 280.0 - 80.0).max(220.0);
                egui::Grid::new("files_grid").striped(true).min_col_width(0.0).show(ui, |ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2(file_w, 20.0),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| { ui.add(egui::Label::new("File").truncate(true)); },
                    );
                    ui.add_sized([90.0, 20.0], egui::Label::new("Original"));
                    ui.add_sized([90.0, 20.0], egui::Label::new("Optimized"));
                    ui.add_sized([130.0, 20.0], egui::Label::new("Saved"));
                    ui.add_sized([280.0, 20.0], egui::Label::new("Status"));
                    ui.add_sized([80.0, 20.0], egui::Label::new(""));
                    ui.end_row();

                    let mut remove_idx: Option<usize> = None;
                    let running = self.running;
                    for (idx, row) in self.rows.iter_mut().enumerate() {
                        let filename = row
                            .original_path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| row.original_path.display().to_string());
                        let resp = ui.allocate_ui_with_layout(
                            egui::vec2(file_w, 20.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| ui.add(egui::Label::new(filename).truncate(true)),
                        );
                        resp.inner.on_hover_text(row.original_path.display().to_string());
                        ui.add_sized([90.0, 20.0], egui::Label::new(batch::format_size(row.original_size)));
                        ui.add_sized(
                            [90.0, 20.0],
                            egui::Label::new(
                                row.optimized_size
                                    .map(batch::format_size)
                                    .unwrap_or_else(|| "-".to_string()),
                            ),
                        );
                        ui.add_sized(
                            [130.0, 20.0],
                            egui::Label::new(batch::format_saved_bytes(row.original_size, row.optimized_size)),
                        );
                        ui.add_sized([280.0, 20.0], egui::Label::new(&row.status));
                        ui.scope(|ui| {
                            ui.set_enabled(!running);
                            if ui.add_sized([80.0, 20.0], egui::Button::new("Remove")).clicked() {
                                remove_idx = Some(idx);
                            }
                        });
                        ui.end_row();
                    }
                    if let Some(idx) = remove_idx {
                        self.rows.remove(idx);
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("oopng_test_{name}_{nanos}"));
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

    fn write_test_png(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, make_test_png_bytes()).unwrap();
        path
    }

    #[test]
    fn add_files_adds_existing_file_with_ready_status_and_size() {
        let dir = tmp_dir("add_files");
        let path = write_test_png(&dir, "a.png");
        let expected_size = std::fs::metadata(&path).unwrap().len();

        let mut app = PngooApp::default();
        app.add_files(vec![path.clone()]);

        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].original_path, path);
        assert_eq!(app.rows[0].current_input_path, path);
        assert_eq!(app.rows[0].original_size, expected_size);
        assert_eq!(app.rows[0].status, "Ready");
        assert_eq!(app.rows[0].optimized_size, None);
    }

    #[test]
    fn add_files_skips_directories() {
        let dir = tmp_dir("skip_dir");
        let mut app = PngooApp::default();
        app.add_files(vec![dir.clone()]);
        assert!(app.rows.is_empty());
    }

    #[test]
    fn add_files_dedupes_same_path() {
        let dir = tmp_dir("dedupe");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.add_files(vec![path.clone(), path.clone()]);
        assert_eq!(app.rows.len(), 1);
    }


    #[test]
    fn safe_write_writes_bytes_and_creates_parent() {
        let dir = tmp_dir("safe_write");
        let dest = dir.join("nested/out.bin");
        crate::pipeline::safe_write(&dest, b"hello").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
    }

    #[test]
    fn safe_write_overwrites_existing_file() {
        let dir = tmp_dir("safe_write_overwrite");
        let dest = dir.join("out.bin");
        std::fs::write(&dest, b"old").unwrap();
        crate::pipeline::safe_write(&dest, b"new").unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new");
    }

    #[test]
    fn process_job_reports_not_png_for_invalid_input() {
        let dir = tmp_dir("not_png");
        let path = dir.join("bad.png");
        std::fs::write(&path, b"not a png").unwrap();
        let row = Row {
            original_path: path.clone(),
            current_input_path: path,
        };
        let result = crate::pipeline::process_job(
            &row,
            &OutputMode::Overwrite,
            &CompressOptions { colors: 256, dithering: true },
            true,
            false,
        );
        assert_eq!(result.status, "Error: not a PNG");
        assert_eq!(result.optimized_size, None);
        assert_eq!(result.current_input_path, None);
    }

    #[test]
    fn process_job_compresses_valid_png_in_overwrite_mode() {
        let dir = tmp_dir("process_ok");
        let path = write_test_png(&dir, "ok.png");
        let row = Row {
            original_path: path.clone(),
            current_input_path: path.clone(),
        };
        let result = crate::pipeline::process_job(
            &row,
            &OutputMode::Overwrite,
            &CompressOptions { colors: 32, dithering: false },
            false,
            false,
        );
        assert!(
            result.status.starts_with("Done")
                || result.status == "Kept original"
                || result.status == "Kept original (not smaller)"
        );
        assert!(result.optimized_size.is_some());
        let on_disk = std::fs::read(&path).unwrap();
        assert!(crate::compress::is_png(&on_disk));
    }

    #[test]
    fn add_files_marks_non_png_as_skipped() {
        let dir = tmp_dir("skip_non_png");
        let path = dir.join("notes.txt");
        std::fs::write(&path, b"hello").unwrap();
        let mut app = PngooApp::default();
        app.add_files(vec![path.clone()]);
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].status, "Skipped: not a PNG");
    }

    #[test]
    fn add_files_marks_metadata_error_as_error_status() {
        let dir = tmp_dir("meta_err");
        let missing = dir.join("missing.png");
        let mut app = PngooApp::default();
        app.add_files(vec![missing.clone()]);

        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].original_path, missing);
        assert_eq!(app.rows[0].original_size, 0);
        assert!(app.rows[0].status.starts_with("Error: cannot read metadata:"));
    }

    #[test]
    fn ingest_dropped_files_ignored_while_running() {
        let dir = tmp_dir("drop_running");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.running = true;
        app.ingest_dropped_files(vec![path]);
        assert!(app.rows.is_empty());
    }

    #[test]
    fn ingest_dropped_files_added_when_not_running() {
        let dir = tmp_dir("drop_idle");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.ingest_dropped_files(vec![path.clone()]);
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].original_path, path);
    }

    #[test]
    fn drain_updates_clears_running_on_finished() {
        let mut app = PngooApp::default();
        app.running = true;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        tx.send(BatchMsg::Finished).unwrap();
        drop(tx);

        app.drain_updates();

        assert!(!app.running);
        assert!(app.rx.is_none());
    }

    #[test]
    fn drain_updates_applies_row_status_and_output_path() {
        let dir = tmp_dir("drain_row");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.running = true;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.rows.push(RowState {
            original_path: path.clone(),
            current_input_path: path.clone(),
            original_size: 10,
            optimized_size: None,
            status: "Queued".to_string(),
        });

        tx.send(BatchMsg::Row {
            index: 0,
            optimized_size: Some(7),
            baseline_size: Some(10),
            status: "Done (+0.0%)".to_string(),
            current_input_path: Some(dir.join("out.png")),
        })
        .unwrap();
        drop(tx);

        app.drain_updates();

        // Disconnect is terminal (F-4 fix): row updates still applied, but run is no longer stuck.
        assert!(!app.running);
        assert!(app.rx.is_none());
        assert_eq!(app.rows[0].status, "Done (+0.0%)");
        assert_eq!(app.rows[0].optimized_size, Some(7));
        assert_eq!(app.rows[0].current_input_path, dir.join("out.png"));
    }

    #[test]
    fn drain_updates_clears_running_on_disconnected_channel() {
        let dir = tmp_dir("drain_disconnect");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.running = true;
        let (tx, rx) = mpsc::channel::<BatchMsg>();
        app.rx = Some(rx);
        app.rows.push(RowState {
            original_path: path.clone(),
            current_input_path: path.clone(),
            original_size: 10,
            optimized_size: None,
            status: "Compressing...".to_string(),
        });
        drop(tx); // simulate worker panic/disconnect without Finished

        app.drain_updates();

        assert!(!app.running);
        assert!(app.rx.is_none());
        assert_eq!(app.rows[0].status, "Error: worker disconnected");
        let summary = app.last_summary.as_deref().unwrap();
        assert!(summary.to_lowercase().contains("disconnected"));
    }

    #[test]
    fn process_job_overwrite_does_not_rewrite_when_not_smaller_even_if_flag_off() {
        let dir = tmp_dir("idempotent_overwrite");
        let path = write_test_png(&dir, "a.png");

        // First pass: optimize aggressively to a small file.
        let row = Row {
            original_path: path.clone(),
            current_input_path: path.clone(),
        };
        let small_opts = CompressOptions { colors: 2, dithering: false };
        let first = crate::pipeline::process_job(&row, &OutputMode::Overwrite, &small_opts, true, false);
        assert!(first.optimized_size.is_some());
        let after_first = std::fs::read(&path).unwrap();

        // Second pass: only_if_smaller is false, but recompressing an already-optimized
        // same-destination file should not churn when output is not smaller.
        let row2 = Row {
            original_path: path.clone(),
            current_input_path: path.clone(),
        };
        let larger_opts = CompressOptions { colors: 256, dithering: false };
        let second = crate::pipeline::process_job(&row2, &OutputMode::Overwrite, &larger_opts, false, false);
        let after_second = std::fs::read(&path).unwrap();

        assert_eq!(after_second, after_first, "overwrite should not churn file bytes");
        assert!(
            !second.status.starts_with("Done"),
            "status should not report a write: {}",
            second.status
        );
    }

    #[test]
    fn start_batch_processes_rows_and_finishes() {
        let dir = tmp_dir("start_batch");
        let good = write_test_png(&dir, "good.png");
        let bad = dir.join("bad.png");
        std::fs::write(&bad, b"not png").unwrap();

        let mut app = PngooApp::default();
        app.add_files(vec![good.clone(), bad.clone()]);
        app.colors = 32;
        app.dithering = false;
        app.overwrite = true;
        app.overwrite_confirmed = true;
        app.only_if_smaller = false;

        let ctx = egui::Context::default();
        app.start_batch(ctx);

        // wait for worker
        for _ in 0..200 {
            app.drain_updates();
            if !app.running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert!(!app.running, "batch should finish");
        assert!(app.rx.is_none());
        assert_eq!(app.rows.len(), 2);
        assert!(app.rows[0].optimized_size.is_some());
        assert!(
            app.rows[0].status.starts_with("Done")
                || app.rows[0].status == "Kept original"
                || app.rows[0].status == "Kept original (not smaller)"
        );
        assert!(app.rows[1].status.contains("not a PNG"));
        assert_eq!(app.rows[1].optimized_size, None);
    }

    #[test]
    fn start_batch_marks_name_collisions_in_save_to_folder_mode() {
        let dir = tmp_dir("start_batch_collision");
        let dir_a = dir.join("a");
        let dir_b = dir.join("b");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        let a = write_test_png(&dir_a, "img.png");
        let b = write_test_png(&dir_b, "img.png");
        let out = dir.join("out");

        let mut app = PngooApp::default();
        app.add_files(vec![a, b]);
        app.overwrite = false;
        app.output_dir = out.display().to_string();
        app.only_if_smaller = false;

        let ctx = egui::Context::default();
        app.start_batch(ctx);

        for _ in 0..200 {
            app.drain_updates();
            if !app.running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert!(!app.running);
        assert!(app
            .rows
            .iter()
            .all(|r| r.status == "Error: output filename collision"));
    }

    #[test]
    fn process_job_writes_to_save_to_folder_destination() {
        let dir = tmp_dir("save_to_folder");
        let src = write_test_png(&dir, "img.png");
        let out_dir = dir.join("out");
        let row = Row {
            original_path: src.clone(),
            current_input_path: src.clone(),
        };
        let result = crate::pipeline::process_job(
            &row,
            &OutputMode::SaveToFolder(out_dir.clone()),
            &CompressOptions { colors: 32, dithering: false },
            false,
            false,
        );

        assert!(result.status.starts_with("Done ("));
        assert!(result.optimized_size.is_some());
        let dest = out_dir.join("img.png");
        assert_eq!(result.current_input_path, Some(dest.clone()));
        let on_disk = std::fs::read(&dest).unwrap();
        assert!(crate::compress::is_png(&on_disk));
        // original unchanged
        let original = std::fs::read(&src).unwrap();
        assert!(crate::compress::is_png(&original));
    }

    #[test]
    fn process_job_reports_read_failure() {
        let dir = tmp_dir("read_fail");
        let missing = dir.join("missing.png");
        let row = Row {
            original_path: missing.clone(),
            current_input_path: missing,
        };
        let result = crate::pipeline::process_job(
            &row,
            &OutputMode::Overwrite,
            &CompressOptions { colors: 256, dithering: true },
            true,
            false,
        );

        assert!(result.status.starts_with("Error: cannot read file:"));
        assert_eq!(result.optimized_size, None);
        assert_eq!(result.current_input_path, None);
    }

    #[test]
    fn drain_updates_marks_queued_rows_cancelled_when_cancelled() {
        let dir = tmp_dir("cancel");
        let a = write_test_png(&dir, "a.png");
        let b = write_test_png(&dir, "b.png");
        let mut app = PngooApp::default();
        app.add_files(vec![a, b]);
        app.running = true;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.cancel = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        app.rows[0].status = "Queued".to_string();
        app.rows[1].status = "Queued".to_string();

        tx.send(BatchMsg::Finished).unwrap();
        drop(tx);
        app.drain_updates();

        assert!(!app.running);
        assert!(app.cancel.is_none());
        assert!(app.rows.iter().all(|r| r.status == "Cancelled"));
    }

    #[test]
    fn drain_updates_counts_terminal_rows_and_builds_summary() {
        let mut app = PngooApp::default();
        app.running = true;
        app.total_jobs = 2;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 100, optimized_size: None, status: "Queued".into() });
        app.rows.push(RowState { original_path: "b.png".into(), current_input_path: "b.png".into(), original_size: 100, optimized_size: None, status: "Queued".into() });

        tx.send(BatchMsg::Row { index: 0, optimized_size: Some(60), baseline_size: Some(100), status: "Done (-40.0%)".into(), current_input_path: Some("a.png".into()) }).unwrap();
        tx.send(BatchMsg::Row { index: 1, optimized_size: Some(120), baseline_size: Some(100), status: "Kept original (not smaller)".into(), current_input_path: None }).unwrap();
        tx.send(BatchMsg::Finished).unwrap();
        drop(tx);

        app.drain_updates();

        assert_eq!(app.processed_jobs, 2);
        assert_eq!(app.ok_count, 1);
        assert_eq!(app.kept_count, 1);
        assert_eq!(app.saved_bytes, 40);
        let summary = app.last_summary.as_deref().unwrap();
        assert!(summary.contains("2 processed"));
        assert!(summary.contains("1 optimized"));
        assert!(summary.contains("1 kept"));
    }

    #[test]
    fn drain_updates_ignores_compressing_status_for_progress() {
        let mut app = PngooApp::default();
        app.running = true;
        app.total_jobs = 1;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 100, optimized_size: None, status: "Queued".into() });

        tx.send(BatchMsg::Row { index: 0, optimized_size: None, baseline_size: None, status: "Compressing...".into(), current_input_path: None }).unwrap();
        tx.send(BatchMsg::Finished).unwrap();
        drop(tx);
        app.drain_updates();

        assert_eq!(app.processed_jobs, 0);
        assert!(!app.running);
        assert_eq!(app.rows[0].status, "Compressing...".to_string());
    }

    #[test]
    fn worker_count_is_bounded() {
        assert_eq!(bounded_worker_count(1), 1);
        assert_eq!(bounded_worker_count(4), 4);
        assert_eq!(bounded_worker_count(32), 8);
    }

    #[test]
    fn preflight_error_does_not_mutate_rows() {
        let mut app = PngooApp::default();
        app.overwrite = false;
        app.output_dir = "   ".to_string();
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 1, optimized_size: None, status: "Ready".into() });

        let err = app.prepare_batch_mode().unwrap_err();

        app.last_error = Some(err);
        assert_eq!(app.rows[0].status, "Ready");
        assert!(app.last_error.as_deref().unwrap().contains("output directory is empty"));
    }

    #[test]
    fn overwrite_mode_requires_confirmation_before_start() {
        let mut app = PngooApp::default();
        app.overwrite = true;
        app.overwrite_confirmed = false;
        assert!(app.overwrite_gate_blocks());
        app.overwrite_confirmed = true;
        assert!(!app.overwrite_gate_blocks());
    }

    #[test]
    fn save_to_folder_mode_does_not_require_overwrite_confirmation() {
        let mut app = PngooApp::default();
        app.overwrite = false;
        app.overwrite_confirmed = false;
        assert!(!app.overwrite_gate_blocks());
    }

    #[test]
    fn start_batch_refuses_unconfirmed_overwrite() {
        let dir = tmp_dir("overwrite_gate");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.add_files(vec![path]);
        app.overwrite = true;
        app.overwrite_confirmed = false;

        app.start_batch(egui::Context::default());

        assert!(!app.running);
        assert!(app
            .last_error
            .as_deref()
            .unwrap_or("")
            .contains("Confirm overwrite"));
    }


    #[test]
    fn remove_error_rows_keeps_non_error_rows() {
        let mut app = PngooApp::default();
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 1, optimized_size: None, status: "Error: not a PNG".into() });
        app.rows.push(RowState { original_path: "b.png".into(), current_input_path: "b.png".into(), original_size: 1, optimized_size: None, status: "Skipped: not a PNG".into() });
        app.rows.push(RowState { original_path: "c.png".into(), current_input_path: "c.png".into(), original_size: 1, optimized_size: Some(1), status: "Done (no size change)".into() });
        app.remove_error_rows();
        assert_eq!(app.rows.len(), 1);
        assert_eq!(app.rows[0].original_path.as_os_str(), "c.png");
    }

    #[test]
    fn requeue_failed_rows_resets_only_failed_cancelled_or_skipped() {
        let mut app = PngooApp::default();
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 1, optimized_size: None, status: "Error: not a PNG".into() });
        app.rows.push(RowState { original_path: "b.png".into(), current_input_path: "b.png".into(), original_size: 1, optimized_size: None, status: "Cancelled".into() });
        app.rows.push(RowState { original_path: "c.png".into(), current_input_path: "c.png".into(), original_size: 1, optimized_size: None, status: "Skipped: not a PNG".into() });
        app.rows.push(RowState { original_path: "d.png".into(), current_input_path: "d.png".into(), original_size: 1, optimized_size: Some(10), status: "Done (saved 25.0%, 250 B)".into() });
        app.requeue_failed_rows();
        assert_eq!(app.rows[0].status, "Ready");
        assert_eq!(app.rows[0].optimized_size, None);
        assert_eq!(app.rows[1].status, "Ready");
        assert_eq!(app.rows[2].status, "Ready");
        assert_eq!(app.rows[3].status, "Done (saved 25.0%, 250 B)");
        assert_eq!(app.rows[3].optimized_size, Some(10));
    }

    #[test]
    fn about_window_state_toggles() {
        let mut app = PngooApp::default();
        assert!(!app.show_about);
        app.show_about = true;
        assert!(app.show_about);
    }

    #[test]
    fn preflight_summary_counts_files_and_total_size() {
        let mut app = PngooApp::default();
        app.rows.push(RowState { original_path: "a.png".into(), current_input_path: "a.png".into(), original_size: 1024, optimized_size: None, status: "Ready".into() });
        app.rows.push(RowState { original_path: "b.png".into(), current_input_path: "b.png".into(), original_size: 2048, optimized_size: None, status: "Error: cannot read metadata: x".into() });
        let summary = app.preflight_summary();
        assert!(summary.contains("2 files"));
        assert!(summary.contains("3.0 KB total"));
        assert!(summary.contains("Overwrite originals"));
    }

    #[test]
    fn collision_warning_counts_save_to_folder_name_conflicts() {
        let mut app = PngooApp::default();
        app.overwrite = false;
        app.output_dir = "/tmp/out".into();
        app.rows.push(RowState { original_path: "/a/logo.png".into(), current_input_path: "/a/logo.png".into(), original_size: 1, optimized_size: None, status: "Ready".into() });
        app.rows.push(RowState { original_path: "/b/logo.png".into(), current_input_path: "/b/logo.png".into(), original_size: 1, optimized_size: None, status: "Ready".into() });
        assert_eq!(app.collision_warning(), Some("Warning: 2 files share an output filename; they will error in Save to folder mode.".to_string()));
    }

    #[test]
    fn drain_updates_stores_baseline_size_for_done_row() {
        let dir = tmp_dir("drain_baseline");
        let path = write_test_png(&dir, "a.png");
        let mut app = PngooApp::default();
        app.running = true;
        let (tx, rx) = mpsc::channel();
        app.rx = Some(rx);
        app.rows.push(RowState {
            original_path: path.clone(),
            current_input_path: path.clone(),
            original_size: 999,
            optimized_size: None,
            status: "Queued".to_string(),
        });

        tx.send(BatchMsg::Row {
            index: 0,
            optimized_size: Some(7),
            baseline_size: Some(10),
            status: "Done (-30.0%)".to_string(),
            current_input_path: Some(dir.join("out.png")),
        })
        .unwrap();
        tx.send(BatchMsg::Finished).unwrap();
        drop(tx);

        app.drain_updates();

        assert_eq!(app.rows[0].optimized_size, Some(7));
        assert_eq!(app.rows[0].status, "Done (-30.0%)");
    }

}
