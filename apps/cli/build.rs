fn main() {
    // The CLI polls nested Git and workflow futures on its main thread.
    // Reserve stack space for debug and release builds on Windows.
    let stack = match std::env::var("TARGET").as_deref() {
        Ok(target) if target.ends_with("-windows-msvc") => "/STACK:4194304",
        Ok(target) if target.ends_with("-windows-gnu") => "-Wl,--stack,4194304",
        _ => return,
    };
    println!("cargo:rustc-link-arg-bin=arlott={stack}");
}
