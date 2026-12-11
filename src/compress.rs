#[derive(Debug, Clone)]
pub struct CompressOptions {
    pub colors: u32,
    pub dithering: bool,
}

#[derive(Debug, Clone)]
pub struct CompressResult {
    pub output_png: Vec<u8>,
    pub original_len: usize,
}

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10])
}

pub fn compress_png_bytes(input: &[u8], opts: &CompressOptions) -> Result<CompressResult, String> {
    if !is_png(input) {
        log::warn!("input is not a PNG ({} bytes)", input.len());
        return Err("not a PNG".to_string());
    }

    let bitmap = lodepng::decode32(input).map_err(|e| {
        let msg = format!("PNG decode error: {e}");
        log::error!("{msg}");
        msg
    })?;
    let width = bitmap.width;
    let height = bitmap.height;

    let rgba: Vec<imagequant::RGBA> = bitmap
        .buffer
        .iter()
        .map(|p| imagequant::RGBA::new(p.r, p.g, p.b, p.a))
        .collect();

    let mut liq = imagequant::new();
    let colors = opts.colors.clamp(2, 256);
    liq.set_max_colors(colors)
        .map_err(|e| format!("imagequant error: {e}"))?;

    let mut img = liq.new_image(rgba, width, height, 0.0).map_err(|e| {
        let msg = format!("imagequant error: {e}");
        log::error!("{msg}");
        msg
    })?;

    let mut res = liq.quantize(&mut img).map_err(|e| {
        let msg = format!("quantize error: {e}");
        log::error!("{msg}");
        msg
    })?;

    let dithering = if opts.dithering { 1.0 } else { 0.0 };
    res.set_dithering_level(dithering).map_err(|e| {
        let msg = format!("dithering error: {e}");
        log::error!("{msg}");
        msg
    })?;

    let (palette, pixels) = res.remapped(&mut img).map_err(|e| {
        let msg = format!("remap error: {e}");
        log::error!("{msg}");
        msg
    })?;

    let mut encoder = lodepng::Encoder::new();
    encoder
        .set_palette(
            &palette
                .iter()
                .map(|c| lodepng::RGBA {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                    a: c.a,
                })
                .collect::<Vec<_>>(),
        )
        .map_err(|e| format!("png encode error: {e}"))?;

    let output_png = encoder.encode(&pixels, width, height).map_err(|e| {
        let msg = format!("png encode error: {e}");
        log::error!("{msg}");
        msg
    })?;

    Ok(CompressResult {
        output_png,
        original_len: input.len(),
    })
}
