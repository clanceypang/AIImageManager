fn main() {
    tauri_build::build();

    // Integration tests mount the real IPC handler on `tauri::test::MockRuntime`,
    // which links the runtime's Windows dialog/window code (TaskDialogIndirect).
    // `tauri-build` embeds the Common Controls v6 manifest into binaries only,
    // so test binaries need the same manifest to start (STATUS_ENTRYPOINT_NOT_FOUND
    // otherwise). Linking it for tests only keeps the main binary untouched.
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=tests.manifest.rc");
        println!("cargo:rerun-if-changed=tests.manifest");
        embed_resource::compile_for_tests("tests.manifest.rc", embed_resource::NONE)
            .manifest_required()
            .expect("embed Common Controls v6 manifest into test binaries");
    }
}
