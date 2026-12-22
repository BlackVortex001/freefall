//! `freefall-app` asks for the current Windows controls (comctl32 version 6);
//! without this Windows draws the Windows 95 ones.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bin=freefall-app=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=freefall-app=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' processorArchitecture='*' \
             publicKeyToken='6595b64144ccf1df' language='*'"
        );
    }
}
