// Vendored build script (scripts/vendor_deps.py): upstream probes
// pkg-config for alsa and panics when the tool or headers are missing; the
// only build output we need is the link directive (bindings are
// pre-generated in src/generated.rs).
fn main() {
    println!("cargo:rustc-link-lib=asound");
}
