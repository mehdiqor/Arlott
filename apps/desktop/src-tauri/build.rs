fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "choose_repository",
        "refresh_repository",
        "new_workspace",
        "graph_open",
        "graph_cancel",
        "graph_window",
        "graph_locate",
        "graph_details",
    ]);
    let attributes = tauri_build::Attributes::new().app_manifest(manifest);
    tauri_build::try_build(attributes).expect("build desktop capability configuration");
}