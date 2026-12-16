//! Compares cached grids with exact DCS heights from a CSV (x,z,...,height,...).
//! Usage: cargo run --release -p dcs-terrain --example accuracy -- <cache> <theatre> <csv>
use dcs_terrain::Terrain;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let terrain = Terrain::load(args[1].as_ref(), &args[2]).unwrap();
    let text = std::fs::read_to_string(&args[3]).unwrap();
    let mut lines = text.lines();
    let header: Vec<&str> = lines.next().unwrap().split(',').collect();
    let col = |n: &str| header.iter().position(|h| *h == n).unwrap();
    let (cx, cz, ch) = (col("x"), col("z"), col("height"));
    for i in 0..terrain.specs().len() {
        let grid = terrain.grid(i).unwrap();
        let mut d: Vec<f64> = lines
            .clone()
            .filter_map(|l| {
                let f: Vec<f64> = l
                    .split(',')
                    .map(|v| v.parse().unwrap_or(f64::NAN))
                    .collect();
                Some((grid.height(f[cx], f[cz])? - f[ch]).abs())
            })
            .collect();
        d.sort_by(f64::total_cmp);
        if d.is_empty() {
            continue;
        }
        let p = |q: f64| d[((d.len() - 1) as f64 * q) as usize];
        println!(
            "{:>6} m grid: {:4} points  median {:5.1} m  p90 {:6.1} m  p99 {:6.1} m  max {:6.1} m",
            grid.spec.step,
            d.len(),
            p(0.5),
            p(0.9),
            p(0.99),
            d[d.len() - 1]
        );
    }
}
