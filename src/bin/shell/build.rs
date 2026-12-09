fn main() {
    // The design system (lib/app/ui) is imported as @matte, as apps do.
    slint_build::compile_with_config("../../ui/app.slint", matte_app_build::config())
        .expect("compiling the .slint UI");
    println!("cargo:rerun-if-changed=../../ui");
    println!(
        "cargo:rerun-if-changed={}",
        matte_app_build::design_system_dir().display()
    );
    println!("cargo:rerun-if-changed=../../../assets/fonts");
}
