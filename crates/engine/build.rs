// Lets this crate's tests find the FFmpeg shared libraries at run time.
// Binaries that use `media` do the same in their own build scripts.
fn main() {
    println!("cargo:rerun-if-env-changed=FFMPEG_DIR");
    let dir = std::env::var("FFMPEG_DIR")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/../../.cache/media/host").to_string());
    let lib = std::path::Path::new(&dir).join("lib");
    let lib = lib.canonicalize().unwrap_or(lib);
    if cfg!(unix) {
        println!("cargo:rustc-link-arg=-Wl,-rpath,{}", lib.display());
    }
}
