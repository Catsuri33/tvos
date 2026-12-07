// Compiles the C layer (csrc/disc.c) and links libdvdread and libbluray. In
// the Buildroot build, CC is the target compiler and its sysroot has the
// headers and libraries; on a desktop, the system's.
fn main() {
    println!("cargo:rerun-if-changed=csrc/disc.c");
    println!("cargo:rerun-if-changed=csrc/disc.h");
    cc::Build::new()
        .file("csrc/disc.c")
        .include("csrc")
        .warnings(true)
        .compile("tdisc");
    for lib in ["dvdread", "bluray"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
