// Compiles the C layer (csrc/tav.c) and links FFmpeg and alsa-lib. In the
// Buildroot build, CC is the target compiler and its sysroot has the
// headers and libraries; on a desktop, the system's.
fn main() {
    println!("cargo:rerun-if-changed=csrc/tav.c");
    println!("cargo:rerun-if-changed=csrc/tav.h");
    cc::Build::new().file("csrc/tav.c").include("csrc").warnings(true).compile("tav");
    for lib in ["avdevice", "avfilter", "avformat", "avcodec", "swscale", "swresample", "avutil", "asound"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
