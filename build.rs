fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        // Fail at link time if the NDK cannot resolve a native dependency.
        println!("cargo:rerun-if-env-changed=ANDROID_NDK_HOME");
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,defs");
        println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
    }
    slint_build::compile(".").expect("Slint build failed");
}
