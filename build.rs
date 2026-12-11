fn main() {
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("none") => println!("cargo:rustc-link-arg=-Tlinkall.x"),
        #[cfg(feature = "eduroam")]
        Ok("espidf") => embuild::espidf::sysenv::output(),
        _ => {}
    }
}
