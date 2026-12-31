fn main() {
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // As the port is linked: above the title's 128 GiB.
        println!("cargo:rustc-link-arg-bins=/BASE:0x40000000000");
        println!("cargo:rustc-link-arg-bins=/STACK:16777216");
    }
}
