fn main() {
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "wait_for_backend",
            "restart_app",
            "pick_folders",
            "set_tray_language",
        ]),
    ))
    .expect("failed to build Tauri command permissions");
}
