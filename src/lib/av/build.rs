// Compiles the C layer (csrc/tav.c, csrc/tonemap.c) and links FFmpeg and alsa-lib. In the
// Buildroot build, CC is the target compiler and its sysroot has the
// headers and libraries; on a desktop, the system's.
fn main() {
    println!("cargo:rerun-if-changed=csrc/tav.c");
    println!("cargo:rerun-if-changed=csrc/tav.h");
    println!("cargo:rerun-if-changed=csrc/tonemap.c");
    println!("cargo:rerun-if-changed=csrc/tonemap.h");
    cc::Build::new().file("csrc/tav.c").file("csrc/tonemap.c").include("csrc").warnings(true).compile("tav");
    for lib in ["avformat", "avcodec", "swscale", "swresample", "avutil", "ass", "asound"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
