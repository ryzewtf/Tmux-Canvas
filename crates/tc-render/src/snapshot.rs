use std::path::PathBuf;

/// Writes `<workspace>/target/snapshots/<name>.png` and returns the path.
pub fn save_png(img: &image::RgbaImage, name: &str) -> PathBuf {
    let dir = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../target/snapshots"
    ));
    std::fs::create_dir_all(&dir).expect("create target/snapshots");
    let path = dir
        .canonicalize()
        .unwrap_or(dir)
        .join(format!("{name}.png"));
    img.save(&path).expect("write snapshot png");
    path
}
