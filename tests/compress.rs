use oopng::compress::{compress_png_bytes, is_png, CompressOptions};

fn make_test_png() -> Vec<u8> {
    // 8x8 RGBA image with a few colors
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
fn is_png_detects_signature() {
    let png = make_test_png();
    assert!(is_png(&png));
    assert!(!is_png(b"not a png"));
    assert!(!is_png(&[]));
}

#[test]
fn compress_png_returns_indexed_png() {
    let png = make_test_png();
    let opts = CompressOptions {
        colors: 256,
        dithering: true,
    };
    let result = compress_png_bytes(&png, &opts).expect("compress should succeed");
    assert!(is_png(&result.output_png));
    assert!(!result.output_png.is_empty());
    assert_eq!(result.original_len, png.len());
}

#[test]
fn compress_rejects_non_png() {
    let opts = CompressOptions {
        colors: 256,
        dithering: true,
    };
    let err = compress_png_bytes(b"not a png", &opts).unwrap_err();
    assert!(err.to_lowercase().contains("png"));
}

#[test]
fn compress_rejects_corrupt_png() {
    let mut bad = vec![137, 80, 78, 71, 13, 10, 26, 10];
    bad.extend_from_slice(b"garbage");
    let opts = CompressOptions {
        colors: 256,
        dithering: false,
    };
    let err = compress_png_bytes(&bad, &opts).unwrap_err();
    assert!(!err.is_empty());
}
