// 防止在 Release 模式下弹出控制台窗口
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering;
use std::thread;

use clipboard_rs::ClipboardWatcher;
use log::{error, info};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager,
};

use tauri_plugin_fs;
use tauri_plugin_global_shortcut;
use tauri_plugin_autostart::MacosLauncher;

use crate::clipboard_manager::ClipboardManager;
use crate::common::globals::{APP_HANDLE, AUTOSTART_ARGS, SHORTCUT_ACTION_MAP, WINDOW_PIN_STATE};
use crate::common::globals::{
    lock_or_recover, DEFAULT_PREVIEW_MAX_CHARS, MCP_SERVER_HANDLE, PREVIEW_MAX_CHARS,
};
use crate::common::models::ClipboardItem;
use crate::core::data_store::{load_all_data, save_all_data, DataStore};
use crate::core::mouse_listener::start_global_click_listener;
use crate::core::text_expand::TextExpander;
use crate::mcp::start_mcp_server;
use tauri::{Emitter, Listener, AppHandle};

/// 搜索时单条内容的默认扫描上限（1 MB）。
///
/// 超过该上限的部分不参与检索，用于把单次搜索的最坏耗时钉在常数级，
/// 避免内存里存在超长正文时搜索卡顿。可在设置中调整。
pub const DEFAULT_SEARCH_SCAN_LIMIT_BYTES: usize = 1024 * 1024;

/// 应用状态，包含剪贴板历史和收藏
pub struct AppState {
    pub history: Arc<Mutex<Vec<ClipboardItem>>>,
    pub favorites: Arc<Mutex<Vec<ClipboardItem>>>,
    /// 历史条目数上限，由「自动清理-按条数」设置驱动；None 表示不限制
    pub history_count_limit: Arc<Mutex<Option<usize>>>,
    /// 搜索时单条内容的扫描上限（字节）
    pub search_scan_limit_bytes: Arc<Mutex<usize>>,
    pub datastore: Arc<DataStore>,
    pub app_handle: AppHandle,
}

impl AppState {
    pub fn new(datastore: DataStore, app_handle: AppHandle) -> Self {
        Self {
            history: Arc::new(Mutex::new(Vec::new())),
            favorites: Arc::new(Mutex::new(Vec::new())),
            history_count_limit: Arc::new(Mutex::new(None)),
            search_scan_limit_bytes: Arc::new(Mutex::new(DEFAULT_SEARCH_SCAN_LIMIT_BYTES)),
            datastore: Arc::new(datastore),
            app_handle,
        }
    }
}

mod clipboard_manager;
mod commands;
mod common;
mod core;
mod decryptors;
mod generators;
mod mcp;
mod sync;

/// 加载 PNG 图标文件并转换为 Tauri Image
fn load_icon(path: &std::path::Path) -> Result<tauri::image::Image<'static>, Box<dyn std::error::Error>> {
    let img = image::open(path)?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(tauri::image::Image::new_owned(rgba.into_raw(), width, height))
}

/// 嵌入的默认图标数据
const DEFAULT_ICON_BYTES: &[u8] = include_bytes!("../icons/32x32.png");

/// 加载默认图标（从嵌入数据）
fn load_default_icon() -> Result<tauri::image::Image<'static>, Box<dyn std::error::Error>> {
    let img = image::load_from_memory(DEFAULT_ICON_BYTES)?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    Ok(tauri::image::Image::new_owned(rgba.into_raw(), width, height))
}

// --- Main Entry ---

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    run_with_setup(|_| Ok(())).unwrap();
}

pub fn run_with_setup<F>(setup: F) -> Result<(), Box<dyn std::error::Error>>
where
    F: FnOnce(&mut tauri::App) -> Result<(), Box<dyn std::error::Error>> + Send + Sync + 'static,
{
    // 日志等级策略：
    // - dev 构建（debug_assertions 启用）：Trace，全量输出便于排查
    // - release 构建：Info，屏蔽调试/追踪级别，减少磁盘 IO 和日志噪声
    #[cfg(debug_assertions)]
    let log_level = log::LevelFilter::Trace;
    #[cfg(not(debug_assertions))]
    let log_level = log::LevelFilter::Info;

    // panic 兜底记录：
    // release 构建带 `windows_subsystem = "windows"`，不挂控制台，panic 默认写 stderr 的信息
    // 会随进程一起消失；后台常驻线程（剪贴板监听、托盘、文本扩展）一旦 panic，
    // 既无从排查也会带走整个线程。这里把 panic 落到日志文件，保留原 hook 以维持
    // debug 构建下的 backtrace 输出。
    {
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| (*s).to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "<non-string panic payload>".to_string());
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown location>".to_string());
            log::error!("PANIC: {} (at {})", message, location);
            previous_hook(info);
        }));
    }

    tauri::Builder::default()
        // 单实例插件必须注册在其他插件之前：插件按注册顺序初始化，
        // 第二个实例必须在其余 setup 跑起来之前就被拦下。
        // 命中已有实例时，第二个实例会把参数转发过去并立即退出（走不到 Builder::run），
        // 因此不会重复启动剪贴板监听、也不会抢同一个全局快捷键。
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // 剪贴板工具被再次启动时，用户预期是「把面板叫出来」而不是毫无反应，
            // 所以这里显示并置焦已有窗口，行为与托盘菜单的「显示界面」保持一致。
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
                info!("Second instance detected; brought existing window to front");
            }
        }))
        .plugin(
            tauri_plugin_log::Builder::default()
                .level(log_level)
                .build(),
        )
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(AUTOSTART_ARGS.to_vec()),
        ))
        .setup(move |app| {
            let app_handle = app.handle().clone();

            // 存储app_handle到全局变量
            {
                let mut app_handle_lock = lock_or_recover(&APP_HANDLE);
                *app_handle_lock = Some(app_handle.clone());
                info!("App handle stored to global variable");
            }

            // 创建 DataStore（打开数据库连接，整个进程生命周期只开一次）
            let app_data_dir = app_handle.path().app_data_dir()
                .map_err(|e| format!("Failed to get app data dir: {}", e))?;
            let datastore = DataStore::from_path(&app_data_dir)
                .map_err(|e| format!("Failed to create data store: {}", e))?;

            // 创建 AppState 并管理
            let app_state = Arc::new(AppState::new(datastore, app_handle.clone()));
            let state_for_setup = app_state.clone();
            app.manage(app_state);

            // 启动全局鼠标监听器，用于检测点击外部窗口
            start_global_click_listener(app_handle.clone());
            info!("Global click listener started");

            // 加载持久化数据
            match load_all_data(&state_for_setup.datastore) {
                Ok((loaded_history, loaded_settings, _text_expand_rules)) => {
                    info!("Loaded {} history items from storage", loaded_history.len());

                    // 剪贴板 HTML 解密器配置：启用开关与密钥（后续保存设置时同步刷新）
                    crate::decryptors::apply_settings(&loaded_settings);

                    // 预览字符上限：先按设置刷新磁盘上的存量预览，再让内存使用刷新后的数据
                    let preview_chars = loaded_settings.get("interface")
                        .and_then(|i| i.get("preview_max_chars"))
                        .and_then(|v| v.as_u64())
                        .map(|v| v as usize)
                        .filter(|v| *v > 0)
                        .unwrap_or(DEFAULT_PREVIEW_MAX_CHARS);
                    PREVIEW_MAX_CHARS.store(preview_chars, Ordering::Relaxed);
                    match state_for_setup.datastore.refresh_previews() {
                        Ok(count) => info!(
                            "Preview max chars set to {}, refreshed {} previews",
                            preview_chars, count
                        ),
                        Err(e) => error!("Failed to refresh stored previews: {}", e),
                    }

                    // 将加载的数据存入history（使用刷新后的预览）
                    let history_to_memory = match state_for_setup.datastore.load_clipboard_history() {
                        Ok(items) => items,
                        Err(e) => {
                            error!("Failed to reload history after preview refresh: {}", e);
                            loaded_history
                        }
                    };
                    {
                        let mut history_lock = lock_or_recover(&state_for_setup.history);
                        *history_lock = history_to_memory;
                    }

                    // 加载收藏数据
                    match state_for_setup.datastore.load_favorites() {
                        Ok(loaded_favorites) => {
                            info!("Loaded {} favorites from storage", loaded_favorites.len());
                            let mut favorites_lock = lock_or_recover(&state_for_setup.favorites);
                            *favorites_lock = loaded_favorites;
                        }
                        Err(e) => {
                            error!("Failed to load favorites: {}", e);
                        }
                    }

                    // 加载搜索扫描上限设置（单位 KB，缺省/非法值回退到默认 1 MB）
                    let search_scan_kb = loaded_settings.get("interface")
                        .and_then(|i| i.get("search_scan_limit_kb"))
                        .and_then(|v| v.as_u64())
                        .map(|v| v as usize)
                        .filter(|kb| *kb > 0);
                    let search_scan_bytes = match search_scan_kb {
                        Some(kb) => kb.saturating_mul(1024),
                        None => DEFAULT_SEARCH_SCAN_LIMIT_BYTES,
                    };
                    {
                        let mut limit_lock = lock_or_recover(&state_for_setup.search_scan_limit_bytes);
                        *limit_lock = search_scan_bytes;
                        info!("Search scan limit set to: {} bytes", search_scan_bytes);
                    }

                    // 恢复上次退出时的窗口 pin 状态：pin 只控制"点击窗口外部是否自动隐藏窗口"，
                    // 需要沿用用户上次的选择，而不是每次启动都固定为已 pin。
                    let pinned = state_for_setup.datastore.load_window_pinned().unwrap_or(true);
                    {
                        let mut pin_lock = lock_or_recover(&WINDOW_PIN_STATE);
                        *pin_lock = pinned;
                    }
                    info!("Window pin state restored from last session: {}", pinned);

                    // 根据设置启用/禁用自启动
                    let startup_launch = loaded_settings.get("software")
                        .and_then(|s| s.get("startup_launch"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true);

                    use tauri_plugin_autostart::ManagerExt;
                    let autolaunch = app_handle.autolaunch();

                    if startup_launch {
                        if let Err(e) = autolaunch.enable() {
                            error!("Failed to enable autostart on startup: {:?}", e);
                        } else {
                            info!("Autostart enabled on startup (setting: {})", startup_launch);
                        }
                    } else {
                        if let Err(e) = autolaunch.disable() {
                            error!("Failed to disable autostart on startup: {:?}", e);
                        } else {
                            info!("Autostart disabled on startup (setting: {})", startup_launch);
                        }
                    }

                    // 启动时根据已加载的 settings 主动注册全局快捷键
                    // 这样即使前端的 initGlobalShortcuts() 因为任何原因
                    // 没有触发 register_global_shortcut invoke，快捷键
                    // 仍然在应用启动后立即可用。
                    use crate::commands::register_shortcut_internal;
                    if let Some(shortcuts) = loaded_settings.get("shortcuts") {
                        let pairs: [(&str, &str); 2] = [
                            ("toggle_interface", "toggle_interface"),
                            ("function_paste", "function_paste"),
                        ];
                        for (config_key, action) in pairs {
                            if let Some(value) = shortcuts.get(config_key).and_then(|v| v.as_str()) {
                                if !value.is_empty() {
                                    if let Err(e) = register_shortcut_internal(&app_handle, value, action) {
                                        error!(
                                            "Failed to register shortcut '{}' for '{}' on startup: {}",
                                            value, action, e
                                        );
                                    } else {
                                        info!(
                                            "Registered shortcut '{}' for '{}' on startup",
                                            value, action
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    error!("Failed to load data: {}, starting with empty history", e);
                }
            };

            // 启动时根据设置执行一次历史清理
            {
                // 默认与前端保持一致：按条数清理默认开启、保留 100 条
                let default_cleanup = serde_json::json!({
                    "count_enabled": true,
                    "count_threshold": 100,
                    "age_enabled": false,
                    "age_days": 0,
                });
                let cleanup_settings = crate::core::data_store::load_all_data(&state_for_setup.datastore)
                    .map(|(_, settings, _)| {
                        if let Some(cleanup) = settings.get("history_cleanup") {
                            cleanup.clone()
                        } else if let Some(legacy) = settings
                            .get("interface")
                            .and_then(|i| i.get("max_history_items"))
                            .and_then(|v| v.as_u64())
                        {
                            // 兼容旧版"最大历史条目数"：迁移为按条数清理
                            serde_json::json!({
                                "count_enabled": true,
                                "count_threshold": legacy,
                                "age_enabled": false,
                                "age_days": 0,
                            })
                        } else {
                            default_cleanup.clone()
                        }
                    })
                    .unwrap_or(default_cleanup);
                crate::commands::run_startup_history_cleanup(&state_for_setup, &cleanup_settings);
            }

            // 确保主窗口始终置顶
            if let Some(window) = app_handle.get_webview_window("main") {
                if let Err(e) = window.set_always_on_top(true) {
                    error!("Failed to set main window always on top: {:?}", e);
                } else {
                    info!("Main window always on top set to true");
                }
            }

            // 自动保存已由实时保存替代，不再需要定时任务

            // 设置全局快捷键事件监听（必须在剪贴板线程之前设置，避免app_handle被移动）
            let app_handle_for_shortcut = app_handle.clone();
            app_handle.listen("global-shortcut", move |event: tauri::Event| {
                // 解析事件payload获取快捷键字符串
                let payload: String = event.payload().to_string();
                let shortcut_str = payload.trim_matches('"');

                // 查找对应的动作
                let action = {
                    let map = lock_or_recover(&SHORTCUT_ACTION_MAP);
                    map.get(shortcut_str).cloned()
                };

                if let Some(action_name) = action {
                    let _ = app_handle_for_shortcut.emit(&format!("shortcut-{}", action_name), ());
                }
            });
            info!("Global shortcut event listener registered");

            // 剪贴板监听独立线程
            let state_for_clipboard = state_for_setup.clone();
            let state_for_tray = state_for_setup.clone();
            let app_handle_for_clipboard = app_handle.clone();
            thread::spawn(move || {
                let manager = ClipboardManager::new(
                    app_handle_for_clipboard,
                    state_for_clipboard.history.clone(),
                    state_for_clipboard.history_count_limit.clone(),
                    state_for_clipboard.datastore.clone()
                );

                // 注意：clipboard-rs 的 Watcher 需要在特定线程模型下运行
                // 这里的实现适用于大多数平台，但在某些严格 UI 线程要求的平台可能需要调整
                let mut watcher =
                    clipboard_rs::ClipboardWatcherContext::new().expect("Failed to init watcher");
                info!("Clipboard watcher started");

                let _watcher_shutdown = watcher.add_handler(manager).get_shutdown_channel();
                watcher.start_watch();
            });

            // 初始化并启动文本扩展
            let text_expander = TextExpander::new(&app_handle);
            // 启动文本扩展监听
            text_expander.start();
            // 将 TextExpander 存入 Tauri 状态管理
            app.manage(Arc::new(Mutex::new(text_expander)));

            // 从设置中读取 MCP 配置并启动服务
            {
                let settings = load_all_data(&state_for_setup.datastore)
                    .map(|(_, settings, _)| settings)
                    .unwrap_or_else(|_| serde_json::json!({}));

                let mcp_enabled = settings.get("mcp")
                    .and_then(|m| m.get("enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);

                let mcp_port = settings.get("mcp")
                    .and_then(|m| m.get("port"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(3000) as u16;

                if mcp_enabled {
                    let history_for_mcp = state_for_setup.history.clone();
                    let app_handle_for_mcp = app_handle.clone();
                    match start_mcp_server(mcp_port, Some(Arc::new(app_handle_for_mcp)), history_for_mcp) {
                        Ok(handle) => {
                            info!("MCP server started successfully on port {}", mcp_port);
                            let mut mcp_handle = lock_or_recover(&MCP_SERVER_HANDLE);
                            *mcp_handle = Some(handle);
                        }
                        Err(e) => {
                            error!("Failed to start MCP server: {}", e);
                        }
                    }
                } else {
                    info!("MCP server not started (disabled in settings)");
                }
            }

            // 初始化多端同步：读取配置、按需启动同步服务端与后台同步任务
            crate::sync::init(&state_for_setup);

            // 创建托盘图标 - 使用 32x32 图标以确保在 Windows 上显示清晰
            let quit = MenuItem::with_id(app, "quit", "退出程序", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&quit])?;

            // 加载 32x32 图标用于托盘（优先使用嵌入的图标）
            let tray_icon = match load_default_icon() {
                Ok(icon) => icon,
                Err(e) => {
                    log::warn!("Failed to load embedded icon: {}", e);
                    // 尝试从资源目录加载
                    match app.path().resolve("icons/32x32.png", tauri::path::BaseDirectory::Resource) {
                        Ok(path) => match load_icon(&path) {
                            Ok(icon) => icon,
                            Err(e) => {
                                log::error!("Failed to load icon from path: {}", e);
                                tauri::image::Image::new_owned(vec![0, 0, 0, 0], 1, 1)
                            }
                        },
                        Err(e) => {
                            log::error!("Failed to resolve icon path: {}", e);
                            tauri::image::Image::new_owned(vec![0, 0, 0, 0], 1, 1)
                        }
                    }
                }
            };

            let _tray = TrayIconBuilder::new()
                .icon(tray_icon)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(
                    |tray: &tauri::tray::TrayIcon<tauri::Wry>, event| match event {
                        TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } => {
                            // 左键点击：显示/聚焦窗口
                            let app = tray.app_handle();
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.set_focus();
                            }
                        }
                        _ => {}
                    },
                )
                .on_menu_event(move |app: &tauri::AppHandle<tauri::Wry>, event| {
                    match event.id.as_ref() {
                        "quit" => {
                            // 保存数据后再退出
                            if let Err(e) = save_all_data(&state_for_tray.datastore, state_for_tray.history.clone()) {
                                error!("Failed to save data on exit: {}", e);
                            }
                            app.exit(0);
                        }
                        _ => {}
                    }
                })
                .build(app)?;

            // 执行外部传入的setup函数
            setup(app)?;

            Ok(())
        })
        .invoke_handler(tauri::generate_handler!(
            commands::get_clipboard_history,
            commands::get_clipboard_content,
            commands::search_clipboard_history,
            commands::clear_history,
            commands::delete_clipboard_item,
            commands::delete_favorite_item,
            commands::toggle_favorite,
            commands::get_favorite_items,
            commands::load_favorites_from_db,
            commands::paste_to_active_window,
            commands::html_to_text,
            commands::markdown_to_html_command,
            commands::copy_to_clipboard_no_history,
            commands::update_global_last_hash,
            commands::apply_no_activate_style,
            commands::set_window_focusable_raw,
            commands::ensure_window_topmost,
            commands::update_window_pin_state,
            commands::get_window_pin_state,
            commands::print_message,
            commands::get_mouse_position,
            commands::save_clipboard_history,
            commands::load_clipboard_history_command,
            commands::save_settings,
            commands::load_settings_command,
            commands::register_global_shortcut,
            commands::unregister_global_shortcut,
            commands::load_text_expand_rules,
            commands::save_text_expand_rules,
            commands::reload_text_expand_rules,
            commands::read_image_as_base64,
            commands::get_image_path,
            commands::set_autostart,
            commands::get_autostart_status,
            commands::get_autostart_info,
            commands::refresh_autostart,
            commands::get_mcp_status,
            commands::start_mcp_service,
            commands::stop_mcp_service,
            commands::restart_mcp_service,
            commands::get_sync_status,
            commands::sync_now,
            commands::test_sync_connection,
            commands::get_sync_deploy_prompt,
            commands::copy_markdown_as_docx,
            commands::update_history_cleanup,
            commands::update_preview_max_chars,
            commands::update_search_scan_limit_kb,
            commands::list_system_fonts,
            commands::clean_history_by_count,
            commands::clean_history_by_age,
            commands::paste_clipboard_item_at_index,
            commands::paste_clipboard_item_rotating,
            commands::reset_rotating_paste,
            commands::setup_quick_paste_shortcuts,
            commands::check_for_update,
            commands::detect_install_type,
            commands::get_default_update_dir,
            commands::download_update,
            commands::install_update
        ))
        .run(tauri::generate_context!())
        .expect("error while running tauri application");

    Ok(())
}
