fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux")
        || std::env::var_os("CARGO_FEATURE_NATIVE_BROWSER").is_none()
    {
        return;
    }
    let webkit = pkg_config::Config::new()
        .atleast_version("2.46")
        .probe("webkit2gtk-4.1")
        .expect("Linux native-browser needs WebKitGTK 4.1 (WebKit 2.46+) development files");
    let x11 =
        pkg_config::probe_library("x11").expect("Linux native-browser needs X11 development files");
    println!("cargo:rerun-if-changed=src/linux_webkit/guest.c");
    cc::Build::new()
        .file("src/linux_webkit/guest.c")
        .includes(webkit.include_paths)
        .includes(x11.include_paths)
        .warnings(true)
        .compile("medousa_linux_webkit");
}
