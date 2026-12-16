//! Renders a terrain image to a PNG file, with timing.
//! Usage: cargo run --release -p dcsm-editor --example render -- <theatre> <west> <south> <east> <north> <width> <out.png>
use std::time::Instant;

use dcs_terrain::Terrain;
use dcsm_editor::render;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = |i: usize| a[i].parse::<f64>().unwrap();
    let bbox = [f(2), f(3), f(4), f(5)];
    let w: usize = a[6].parse().unwrap();
    let h = ((bbox[3] - bbox[1]) / (bbox[2] - bbox[0]) * w as f64).round() as usize;
    let root = dcs_terrain::cache::default_root().unwrap();
    let start = Instant::now();
    let terrain = Terrain::load(&root, &a[1]).unwrap();
    let rgba = render::render(&terrain, bbox, w, h).unwrap();
    let first = start.elapsed();
    let start = Instant::now();
    let rgba2 = render::render(&terrain, bbox, w, h).unwrap();
    assert_eq!(rgba, rgba2);
    println!(
        "{w} x {h}: first {first:?} (with loading), again {:?}",
        start.elapsed()
    );
    std::fs::write(&a[7], render::png(&rgba, w, h)).unwrap();
}
