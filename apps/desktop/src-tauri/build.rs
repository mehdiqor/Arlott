fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "choose_repository",
        "refresh_repository",
        "new_workspace",
    ]);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    tauri_build::try_build(attributes).expect("build desktop capability configuration");
}
