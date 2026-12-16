//! Prints an overview grid as a block map: '#' modelled ground, '~' water,
//! '.' filler; plus the filler height and height statistics.
//! Usage: cargo run --release -p dcs-terrain --example overview -- <cache> <theatre> [block km]
use dcs_terrain::{Surface, Terrain};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let terrain = Terrain::load(args[1].as_ref(), &args[2]).unwrap();
    let block: usize = args.get(3).map(|b| b.parse().unwrap()).unwrap_or(50);
    let ov = terrain.overview().unwrap().expect("no overview");
    let s = ov.spec;
    let filler = ov.filler_height();
    let (mut ground, mut water, mut fill) = (0, 0, 0);
    for i in 0..s.nx {
        for j in 0..s.nz {
            let surface = Surface::from_code(ov.surface[i * s.nz + j]);
            if ov.is_modelled_ground(i, j, filler) {
                ground += 1;
            } else if surface.is_ground() {
                fill += 1;
            } else {
                water += 1;
            }
        }
    }
    println!(
        "{}: {} x {} km, filler {:?}, modelled ground {} km², water {} km², filler {} km²",
        args[2], s.nx, s.nz, filler, ground, water, fill
    );
    let n = block * 1000 / s.step as usize;
    for bi in (0..s.nx).step_by(n).rev() {
        let mut line = format!(
            "x {:>6} ",
            (s.x0 as i64 + (bi * s.step as usize) as i64) / 1000
        );
        for bj in (0..s.nz).step_by(n) {
            let (mut g, mut w, mut t) = (0, 0, 0);
            for i in bi..(bi + n).min(s.nx) {
                for j in bj..(bj + n).min(s.nz) {
                    t += 1;
                    if ov.is_modelled_ground(i, j, filler) {
                        g += 1;
                    } else if !Surface::from_code(ov.surface[i * s.nz + j]).is_ground() {
                        w += 1;
                    }
                }
            }
            line.push(if g * 10 > t {
                '#'
            } else if w * 2 > t {
                '~'
            } else {
                '.'
            });
        }
        println!("{line}");
    }
}
