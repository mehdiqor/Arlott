#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod graph;
mod repositories;
mod workflows;

use repositories::{BridgeError, Repositories, RepositoryView};
use tauri::{Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_dialog::DialogExt;
use tokio::sync::oneshot;

#[tauri::command]
async fn choose_repository(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
) -> Result<Option<RepositoryView>, BridgeError> {
    let label = window.label().to_owned();
    let selection = repositories.select(&label)?;
    let (send, receive) = oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Open Git repository")
        .set_can_create_directories(false)
        .pick_folder(move |selected| {
            let _ = send.send(selected);
        });
    let Some(path) = receive.await.map_err(|_| BridgeError::WindowFailed)? else {
        return Ok(None);
    };
    let path = path.into_path().map_err(|_| BridgeError::ReadFailed)?;
    let repository = repositories.bind(&label, selection, path).await?;
    let _ = window.set_title(&repository.title());
    Ok(Some(repository))
}

#[tauri::command]
async fn refresh_repository(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
    handle: String,
) -> Result<RepositoryView, BridgeError> {
    repositories.refresh(window.label(), &handle).await
}

#[tauri::command]
async fn new_workspace(
    window: WebviewWindow,
    repositories: State<'_, Repositories>,
) -> Result<(), BridgeError> {
    let label = repositories.register_new()?;
    if WebviewWindowBuilder::new(
        window.app_handle(),
        &label,
        WebviewUrl::App("index.html".into()),
    )
    .title("Arlott")
    .inner_size(1080.0, 690.0)
    .min_inner_size(540.0, 480.0)
    .build()
    .is_err()
    {
        repositories.close(&label);
        return Err(BridgeError::WindowFailed);
    }
    Ok(())
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Repositories::default())
        .setup(|app| {
            app.state::<Repositories>()
                .register("main")
                .map_err(|_| std::io::Error::other("initialize the workspace"))?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if matches!(event, WindowEvent::Destroyed) {
                window.state::<Repositories>().close(window.label());
            }
        })
        .invoke_handler(tauri::generate_handler![
            choose_repository,
            refresh_repository,
            new_workspace,
            graph::graph_open,
            graph::graph_cancel,
            graph::graph_window,
            graph::graph_locate,
            graph::graph_details,
            workflows::workspace_bind_path,
            workflows::workspace_changes,
            workflows::workspace_diff,
            workflows::workspace_conflict,
            workflows::workspace_blame,
            workflows::workspace_file_history,
            workflows::workspace_history,
            workflows::workspace_advanced,
            workflows::workspace_rebase_commits,
            workflows::workspace_rebase_simulate,
            workflows::workspace_stage_selection,
            workflows::workspace_stage_file,
            workflows::workspace_commit,
            workflows::workspace_cherry_pick,
            workflows::workspace_revert,
            workflows::workspace_stash_apply,
            workflows::workspace_rebase,
            workflows::workspace_resolve_conflict,
            workflows::workspace_operation,
            workflows::workspace_tag,
            workflows::workspace_remote,
            workflows::workspace_submodule_update,
            workflows::workspace_history_move
        ])
        .run(tauri::generate_context!())
        .expect("run Arlott Desktop");
}
