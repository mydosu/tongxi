#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod folder_picker;
mod quota;
mod commands;
mod core;
mod events;
mod shell;
mod tauri_shell;
mod web_assets;
mod project_inquiries;
mod project_brain;
mod brain_watch;
mod project_requests;
mod prompts;
mod quota_reset;
mod cli_open;
mod cli_transcript;
mod acp_transport;
mod agent_setup;
mod albion;
mod albion_openai;
#[cfg(test)]
mod attachment_tests;
mod attachments;
mod avatars;
mod backgrounds;
#[cfg(test)]
mod chat_question_tests;
mod chat_questions;
mod chat_text;
mod claude;
mod clients;
mod companion;
mod codex;
mod conversation_cleanup;
mod goat;
mod discussion;
mod dsh;
mod group_store;
mod hermes;
mod opencode;
mod antigravity;
mod updater;
mod diagnostics;
mod models;
mod process_scope;
mod project_memory;
mod project_sessions;
mod project_store;
mod project_tools;
mod project_worktree;
mod pricing;
mod remote_gateway;
mod rpc;
mod service_apply;
mod service_install;
mod service_plans;
mod service_updates;
mod services;
mod store;
mod tauri_commands;

use std::sync::Arc;
use tauri::Manager;

/// 关同席：有主脑正在回复就先让它写交接，写完（最多两分钟）再退出；等的时候再关一次直接退出。
fn quit(app: &tauri::AppHandle) {
    if let Some(core) = app.try_state::<Arc<core::Core>>() {
        core.request_quit();
    }
}

/// 同席启动时：还开着的 CLI 窗口继续盯着；已经关掉的立刻收回（补上 CLI 里的对话）。
fn restore_cli_handoffs(app: &tauri::AppHandle) {
    let core = app.state::<Arc<core::Core>>().inner().clone();
    let saved = core
        .store
        .lock()
        .ok()
        .and_then(|store| store.saved_cli_handoffs().ok())
        .unwrap_or_default();
    for (conversation_id, agent_id, _, pid, _) in saved {
        match cli_open::Window::attach(pid) {
            Some(window) => commands::runtimes::watch_cli(
                core.store.clone(),
                core.events.clone(),
                window,
                conversation_id,
                agent_id,
            ),
            None => {
                let core = core.clone();
                std::thread::spawn(move || {
                    cli_open::finish(&core.store, &conversation_id, &agent_id);
                    commands::runtimes::emit_cli_handoffs_with(&core.store, &core.events);
                });
            }
        }
    }
}

/// 没装 WebView2 运行时（老的 Win10、精简系统）窗口根本建不起来，进程会静默退出：
/// 先弹个框说明原因，点「是」打开微软的下载页。
#[cfg(windows)]
fn webview2_missing() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_ICONWARNING, MB_YESNO};
    if tauri::webview_version().is_ok() {
        return false;
    }
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let text = wide("同席需要 Microsoft Edge WebView2 运行时，这台电脑上还没有安装。

点「是」打开微软官方下载页（选 Evergreen Bootstrapper），装好后重新打开同席。");
    let title = wide("同席");
    if unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING) } == IDYES {
        let _ = std::process::Command::new("explorer.exe").arg("https://developer.microsoft.com/microsoft-edge/webview2/").spawn();
    }
    true
}

fn main() {
    #[cfg(windows)]
    if webview2_missing() {
        return;
    }
    // 不把启动同席那个环境里的 OpenViking 身份（例如从 Claude Code 里重启同席时继承的
    // OPENVIKING_API_KEY）传给成员：Codex 等插件以环境变量为先，会把记忆写成那个 agent。
    // 各成员只读自己的 ovcli.conf 配置。
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("OPENVIKING_")
        {
            std::env::remove_var(name);
        }
    }
    let args: Vec<_> = std::env::args_os().collect();
    if args.get(1).is_some_and(|arg| arg == "--project-chat-tools") {
        let result = if args.len() == 4 {
            project_tools::serve_project_chat(
                std::path::Path::new(&args[2]),
                &args[3].to_string_lossy(),
            )
        } else {
            Err("项目 Agent 私聊工具启动参数无效".into())
        };
        if result.is_err() {
            std::process::exit(1);
        }
        return;
    }
    // 全局快捷键 Ctrl+Shift+H：和托盘、HUD 自己的退出按钮共用 shell.set_hud_enabled 这一对路径。
    let hud_shortcut = tauri_shell::hud_shortcut();
    let shortcut_plugin = tauri_plugin_global_shortcut::Builder::new()
        .with_handler(move |app, shortcut, event| {
            if shortcut != &hud_shortcut
                || event.state() != tauri_plugin_global_shortcut::ShortcutState::Pressed
            {
                return;
            }
            let app = app.clone();
            // 处理器跑在事件循环线程上：建/收窗口必须派发到别处做，别在这里同步调用。
            tauri::async_runtime::spawn(async move {
                if let Some(core) = app.try_state::<Arc<core::Core>>() {
                    let enabled = app.get_webview_window("hud").is_none();
                    let _ = core.shell.set_hud_enabled(enabled);
                }
            });
        })
        .build();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            tauri_shell::focus_main_window(app);
        }))
        .plugin(shortcut_plugin)
        .setup(|app| {
            let directory = match std::env::var_os("AGENT_HUB_DATA_DIR") {
                Some(value) => {
                    let path = std::path::PathBuf::from(value);
                    if !path.is_absolute() {
                        return Err("AGENT_HUB_DATA_DIR must be absolute".into());
                    }
                    path
                }
                None => app.path().app_local_data_dir()?,
            };
            let events = events::EventBus::new();
            let event_subscription = events.subscribe();
            let shell = tauri_shell::TauriShell::new(
                app.handle().clone(),
                events.clone(),
                directory.clone(),
            );
            let core = core::Core::boot(directory.clone(), events, shell)
                .map_err(std::io::Error::other)?;
            app.manage(core.clone());
            // 热键被别的程序占用只记日志，不让应用起不来；能注册时行为和以前一致。
            {
                use tauri_plugin_global_shortcut::GlobalShortcutExt;
                if let Err(error) = app.global_shortcut().register(tauri_shell::hud_shortcut()) {
                    eprintln!("注册 HUD 快捷键失败（可能被占用）：{error}");
                }
            }
            remote_gateway::init(&core, tauri_shell::TauriAssets::new(app.handle().clone()))
                .map_err(std::io::Error::other)?;
            {
                let app = app.handle().clone();
                std::thread::spawn(move || {
                    use tauri::Emitter;
                    while let Ok(event) = event_subscription.recv() {
                        let _ = app.emit_str(event.name, event.payload.to_string());
                    }
                });
            }
            restore_cli_handoffs(app.handle());
            // 最小化收进托盘（销毁窗口还内存）；关闭按钮直接退出程序（走 app.exit，RunEvent::Exit 的清理照常执行）。
            tauri_shell::build_main_window(app.handle(), &directory)?;
            let menu = tauri::menu::MenuBuilder::new(app)
                .item(&tauri::menu::MenuItem::with_id(
                    app,
                    "show",
                    "显示主窗口",
                    true,
                    None::<&str>,
                )?)
                .item(&tauri::menu::MenuItem::with_id(
                    app,
                    "quit",
                    "退出",
                    true,
                    None::<&str>,
                )?)
                .build()?;
            let mut tray = tauri::tray::TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("同席 · Agent Hub")
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    // 托盘唤回主窗口时，如果 HUD 还开着就一并收掉（保持「只有一个面」）。
                    "show" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Some(core) = app.try_state::<Arc<core::Core>>() {
                                let _ = core.shell.set_hud_enabled(false);
                            } else {
                                tauri_shell::focus_main_window(&app);
                            }
                        });
                    }
                    "quit" => quit(app),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let tauri::tray::TrayIconEvent::Click {
                        button: tauri::tray::MouseButton::Left,
                        button_state: tauri::tray::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tauri_shell::focus_main_window(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon().cloned() {
                tray = tray.icon(icon);
            }
            tray.build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            tauri_commands::brain_wrap_up,
            tauri_commands::list_agents,
            tauri_commands::list_conversations,
            tauri_commands::set_conversation_order,
            tauri_commands::get_conversation,
            tauri_commands::create_conversation,
            tauri_commands::rename_conversation,
            tauri_commands::archive_conversation,
            tauri_commands::delete_conversation,
            tauri_commands::remove_conversation_item,
            tauri_commands::pending_chat_questions,
            tauri_commands::answer_chat_question,
            tauri_commands::cancel_chat_question,
            tauri_commands::stage_attachment,
            tauri_commands::attachment_data,
            tauri_commands::local_image,
            tauri_commands::reveal_file,
            tauri_commands::paste_clipboard_files,
            tauri_commands::project_inquiries,
            tauri_commands::answer_project_inquiry,
            tauri_commands::brain_overview,
            tauri_commands::brain_live_jobs,
            tauri_commands::stop_brain_job,
            tauri_commands::cancel_project_request,
            tauri_commands::remove_brain_items,
            tauri_commands::brain_watch_action,
            tauri_commands::update_group_members,
            tauri_commands::save_local_message,
            tauri_commands::app_info,
            tauri_commands::codex_status,
            tauri_commands::connect_codex,
            tauri_commands::disconnect_codex,
            tauri_commands::send_codex_message,
            tauri_commands::cancel_codex_run,
            tauri_commands::hermes_status,
            tauri_commands::connect_hermes,
            tauri_commands::disconnect_hermes,
            tauri_commands::send_hermes_message,
            tauri_commands::cancel_hermes_run,
            tauri_commands::set_session_settings,
            tauri_commands::dsh_status,
            tauri_commands::connect_dsh,
            tauri_commands::disconnect_dsh,
            tauri_commands::send_dsh_message,
            tauri_commands::cancel_dsh_run,
            tauri_commands::claude_status,
            tauri_commands::connect_claude,
            tauri_commands::disconnect_claude,
            tauri_commands::send_claude_message,
            tauri_commands::steer_agent_message,
            tauri_commands::open_in_cli,
            tauri_commands::set_agent_default_model,
            tauri_commands::hermes_profiles,
            tauri_commands::set_hermes_profile,
            tauri_commands::set_session_profile,
            tauri_commands::default_workspace,
            tauri_commands::set_default_workspace,
            tauri_commands::set_session_cwd,
            tauri_commands::reclaim_cli_session,
            tauri_commands::cli_handoffs,
            tauri_commands::cancel_claude_run,
            tauri_commands::albion_status,
            tauri_commands::connect_albion,
            tauri_commands::disconnect_albion,
            tauri_commands::send_albion_message,
            tauri_commands::cancel_albion_run,
            tauri_commands::check_app_update,
            tauri_commands::export_diagnostics,
            tauri_commands::apply_app_update,
            tauri_commands::opencode_status,
            tauri_commands::connect_opencode,
            tauri_commands::disconnect_opencode,
            tauri_commands::send_opencode_message,
            tauri_commands::cancel_opencode_run,
            tauri_commands::antigravity_status,
            tauri_commands::connect_antigravity,
            tauri_commands::disconnect_antigravity,
            tauri_commands::send_antigravity_message,
            tauri_commands::cancel_antigravity_run,
            tauri_commands::discussion_status,
            tauri_commands::start_discussion,
            tauri_commands::cancel_discussion,
            tauri_commands::list_projects,
            tauri_commands::register_project,
            tauri_commands::bind_project,
            tauri_commands::set_project_coordinator,
            tauri_commands::set_project_grants,
            tauri_commands::set_project_spend_cap,
            tauri_commands::set_project_permission,
            tauri_commands::set_project_accept,
            tauri_commands::project_session_bindings,
            tauri_commands::bind_project_sessions,
            tauri_commands::add_project_seat,
            tauri_commands::scan_agents,
            tauri_commands::companion_config,
            tauri_commands::save_companion,
            tauri_commands::test_companion,
            tauri_commands::list_backgrounds,
            tauri_commands::background_image,
            tauri_commands::add_background,
            tauri_commands::set_background_mode,
            tauri_commands::set_background_focus,
            tauri_commands::pick_folder,
            tauri_commands::remove_background,
            tauri_commands::install_agent,
            tauri_commands::setup_agent,
            tauri_commands::remove_project_seat,
            tauri_commands::rename_project_seat,
            tauri_commands::rename_agent,
            tauri_commands::leader_name,
            tauri_commands::set_agent_avatar,
            tauri_commands::own_avatars,
            tauri_commands::set_own_avatar,
            tauri_commands::set_project_summary,
            tauri_commands::release_project,
            tauri_commands::service_inventory,
            tauri_commands::check_service_update,
            tauri_commands::prepare_service_update,
            tauri_commands::restart_service,
            tauri_commands::refresh_models,
            tauri_commands::update_service,
            tauri_commands::service_update_status,
            tauri_commands::apply_service_update,
            tauri_commands::rollback_service_update,
            tauri_commands::set_hud_enabled,
            tauri_commands::set_hud_bounds,
            tauri_commands::native_sessions,
            tauri_commands::open_agent_client,
            tauri_commands::attach_native_session,
            tauri_commands::share_project_agent_message,
            tauri_commands::remote_gateway_status,
            tauri_commands::set_remote_gateway,
            tauri_commands::reset_remote_gateway_token
        ])
        .build(tauri::generate_context!())
        .expect("Agent Hub failed to start")
        .run(|app, event| {
            // 主窗口收进托盘时被销毁，窗口全没了也别退出；app.exit 带退出码，照常退。
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
                api.prevent_exit();
            }
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(core) = app.try_state::<Arc<core::Core>>() {
                    core.shutdown();
                }
            }
        });
}
