use std::sync::Arc;

fn load_icon() -> Option<Arc<eframe::egui::IconData>> {
    let bytes = include_bytes!("../assets/oopng.png");
    let image = lodepng::decode32(bytes).ok()?;
    Some(Arc::new(eframe::egui::IconData {
        rgba: image.buffer.into_iter().flat_map(|p| [p.r, p.g, p.b, p.a]).collect(),
        width: image.width as u32,
        height: image.height as u32,
    }))
}

fn main() -> eframe::Result<()> {
    env_logger::init();
    let mut viewport = eframe::egui::ViewportBuilder::default().with_inner_size([1040.0, 720.0]);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "oopng",
        options,
        Box::new(|_cc| Box::new(oopng::app::PngooApp::from_loaded_settings())),
    )
}
