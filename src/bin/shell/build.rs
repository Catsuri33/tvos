fn main() {
    slint_build::compile_with_config(
        "../../ui/app.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent".into()),
    )
    .expect("compiling the .slint UI");
    println!("cargo:rerun-if-changed=../../ui");
    println!("cargo:rerun-if-changed=../../../assets/fonts");
}
