//! Embeds the app icon (`assets/working.ico`, from `scripts/logo.sh`), the version information Explorer shows, and the
//! application manifest (`assets/working.manifest`) in the Windows executable. Nothing to do for other targets.
//!
//! The manifest is the one GPUI ships: per-monitor DPI awareness, the segment heap, and Common Controls 6, without which
//! the executable does not start (`TaskDialogIndirect` is missing). GPUI Fast leaves the manifest to the app under
//! gpui-kit (its `windows-manifest-provided-by-host` feature).

fn main() {
  println!("cargo:rerun-if-changed=assets/working.ico");
  println!("cargo:rerun-if-changed=assets/working.manifest");
  #[cfg(windows)]
  if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
    embed_resources();
  }
}

#[cfg(windows)]
fn embed_resources() {
  let compiled = winresource::WindowsResource::new()
    .set_icon("assets/working.ico")
    .set_manifest_file("assets/working.manifest")
    .set("ProductName", "Working")
    .set("FileDescription", "Working")
    .set("LegalCopyright", "MIT License")
    .compile();
  if let Err(error) = compiled {
    println!("cargo::error=could not embed the Windows resources: {error}");
  }
}
