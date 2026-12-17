use luban_toolpath_poc::raster::*;
fn img(v: u8) -> image::DynamicImage { image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(40, 40, image::Rgb([v, v, v]))) }
fn burnt(v: u8) -> f64 {
    let s = RasterSettings { width_mm: 8.0, height_mm: 8.0, fill_interval: 0.1, mode: Mode::Halftone(10), ..Default::default() };
    let (b, _, _) = burn_bitmap(&img(v), &s).unwrap();
    b.iter().filter(|&&x| x).count() as f64 / b.len() as f64
}
#[test]
fn dots_grow_with_darkness_and_white_and_black_are_exact() {
    assert_eq!(burnt(255), 0.0);
    assert!(burnt(0) > 0.99);
    let (a, b, c) = (burnt(200), burnt(128), burnt(50));
    assert!(a < b && b < c, "{a} {b} {c}");
    assert!((b - 0.5).abs() < 0.12, "mid grey burns about half: {b}");
}
