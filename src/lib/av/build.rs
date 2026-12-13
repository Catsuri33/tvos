// Compiles the C layer (csrc/tav.c, csrc/tonemap.c) and links FFmpeg, libva and alsa-lib. In the
// Buildroot build, CC is the target compiler and its sysroot has the
// headers and libraries; on a desktop, the system's.
fn main() {
    println!("cargo:rerun-if-changed=csrc/tav.c");
    println!("cargo:rerun-if-changed=csrc/tav.h");
    println!("cargo:rerun-if-changed=csrc/tonemap.c");
    println!("cargo:rerun-if-changed=csrc/tonemap.h");
    println!("cargo:rerun-if-changed=csrc/va_probe.c");
    // libva, where the system has it (not the QEMU board's): frames for
    // display planes are exported as DMA-BUFs with it. Without it, frames
    // are always converted by the CPU.
    // Some distributions keep the headers out of the default search path
    // (Fedora: /usr/include/ffmpeg): pkg-config knows where. Without
    // pkg-config, or when it doesn't know a library, the compiler's own
    // search path is tried.
    let includes: Vec<_> = [
        "libavformat",
        "libavcodec",
        "libswscale",
        "libswresample",
        "libavutil",
        "libass",
        "alsa",
        "libva",
    ]
    .iter()
    .filter_map(|lib| {
        // env_metadata: rerun when the environment pkg-config reads
        // (PKG_CONFIG_PATH, _LIBDIR, _SYSROOT_DIR...) changes.
        pkg_config::Config::new()
            .cargo_metadata(false)
            .env_metadata(true)
            .probe(lib)
            .ok()
    })
    .flat_map(|lib| lib.include_paths)
    .collect();
    let vaapi = cc::Build::new()
        .file("csrc/va_probe.c")
        .includes(&includes)
        .cargo_metadata(false)
        .cargo_warnings(false)
        .try_compile("tav_va_probe")
        .is_ok();
    // The VA-API decision is kept until something it depends on changes.
    // Declaring any rerun-if-changed turns off cargo's "rerun on any
    // change", and a board's target dir outlives a libva added to or taken
    // out of it (matte-rebuild): watch the header that was found, and the
    // directories pkg-config looks in, where libva.pc appears or goes.
    // (CC and CFLAGS are declared by cc's build of tav below.)
    for dir in &includes {
        let header = dir.join("va/va.h");
        if header.exists() {
            println!("cargo:rerun-if-changed={}", header.display());
        }
    }
    for dir in pkg_config_dirs() {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    let mut build = cc::Build::new();
    build
        .file("csrc/tav.c")
        .file("csrc/tonemap.c")
        .include("csrc")
        .includes(&includes)
        .warnings(true);
    if vaapi {
        build.define("TAV_VAAPI", None);
    }
    build.compile("tav");
    let mut libs = vec![
        "avformat",
        "avcodec",
        "swscale",
        "swresample",
        "avutil",
        "ass",
        "asound",
    ];
    if vaapi {
        libs.push("va");
    }
    for lib in libs {
        println!("cargo:rustc-link-lib={lib}");
    }
}

/// The directories pkg-config reads .pc files from: PKG_CONFIG_PATH, then
/// PKG_CONFIG_LIBDIR or, without it, pkg-config's own default path. Only
/// those that exist (cargo reruns every time for a missing one).
fn pkg_config_dirs() -> Vec<std::path::PathBuf> {
    let split = |s: &str| -> Vec<std::path::PathBuf> {
        std::env::split_paths(s).filter(|p| !p.as_os_str().is_empty()).collect()
    };
    let mut dirs = Vec::new();
    if let Ok(path) = std::env::var("PKG_CONFIG_PATH") {
        dirs.extend(split(&path));
    }
    match std::env::var("PKG_CONFIG_LIBDIR") {
        Ok(libdir) => dirs.extend(split(&libdir)),
        Err(_) => {
            let pkg_config = std::env::var("PKG_CONFIG").unwrap_or_else(|_| "pkg-config".into());
            if let Ok(out) = std::process::Command::new(pkg_config)
                .args(["--variable", "pc_path", "pkg-config"])
                .output()
            {
                dirs.extend(split(String::from_utf8_lossy(&out.stdout).trim()));
            }
        }
    }
    dirs.retain(|d| d.is_dir());
    dirs.dedup();
    dirs
}
