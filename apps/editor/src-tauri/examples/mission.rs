//! Prints what the editor sees of a mission (repository folder or .miz).
//! Usage: cargo run -p dcsm-editor --example mission -- <path>
fn main() {
    let path = std::env::args().nth(1).expect("path");
    let m = dcsm_editor::load_mission(path.as_ref()).unwrap();
    let units: usize = m.groups.iter().map(|g| g.units.len()).sum();
    println!(
        "{}: {} groups, {units} units, theatre {}",
        m.path,
        m.groups.len(),
        m.theatre
    );
    for g in m.groups.iter().take(3) {
        let first = g.units.first().map(|u| (&u.type_name, u.east, u.north));
        println!(
            "  {} {} {} {first:?}, route {} points",
            g.side,
            g.category,
            g.name,
            g.route.len()
        );
    }
}
