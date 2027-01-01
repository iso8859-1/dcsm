//! Release builds need no `vcruntime140.dll`, which Windows lacks until
//! some program installs it (the editor does the same).
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("PROFILE").as_deref() == Ok("release") {
        static_vcruntime::metabuild();
    }
}
