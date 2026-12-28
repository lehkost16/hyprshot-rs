fn main() {
    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=resources/slate.rc");
        println!("cargo:rerun-if-changed=resources/slate.ico");
        embed_resource::compile("resources/slate.rc", embed_resource::NONE)
            .manifest_optional()
            .expect("Failed to compile Windows icon resource");
    }
}
