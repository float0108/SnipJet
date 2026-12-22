use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use std::process::Command;
use std::path::PathBuf;
use std::env;
use std::fs;

// 导入Windows API（仅Windows平台）
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::HWND;
#[cfg(target_os = "windows")]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE,
    HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, WS_EX_NOACTIVATE, WS_EX_TOPMOST,
};
#[cfg(target_os = "windows")]
use windows::Win32::Foundation::POINT;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use clipboard_rs::{Clipboard, ClipboardContent, ClipboardContext};
use clipboard_rs::common::{RustImage, RustImageData};
use enigo::{Enigo, Key, KeyboardControllable};
use log::{error, info, warn};
use tauri::{Manager, State, AppHandle, Emitter};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};

use crate::clipboard_manager::ClipboardManager;
use crate::common::globals::{
    APP_HANDLE, AUTOSTART_ARGS, DEFAULT_PREVIEW_MAX_CHARS, LAST_HASH, PREVIEW_MAX_CHARS,
    ROTATING_PASTE_LAST_INDEX, SHORTCUT_ACTION_MAP, SYSTEM_FONTS_CACHE, WINDOW_PIN_STATE,
    lock_or_recover, set_clipboard_ignore_for,
};
use crate::generators::html_generator::markdown_to_html;
use crate::common::models::ClipboardItem;
use crate::AppState;

use std::sync::atomic::Ordering;

// 引入你的其他依赖，例如 ClipboardManager, LAST_HASH 等
#[tauri::command]
pub fn get_clipboard_history(
    state: State<'_, Arc<AppState>>,
    limit: Option<usize>,
    offset: Option<usize>,
) -> Vec<ClipboardItem> {
    let history = lock_or_recover(&state.history);
    let total = history.len();
    // 边界保护：offset 超过总量时直接返回空数组，避免无意义的 skip
    if total == 0 {
        return vec![];
    }
    let offset = offset.unwrap_or(0).min(total);

    match limit {
        Some(0) => {
            // limit=0 显式表示空
            vec![]
        }
        None => {
            // limit=None 表示全部
            history.iter().skip(offset).map(|it| it.to_list_item()).collect()
        }
        Some(limit) => {
            // 指定 limit，最多为 500
            let limit = limit.min(500);
            history
                .iter()
                .skip(offset)
                .take(limit)
                .map(|it| it.to_list_item())
                .collect()
        }
    }
}

/// 按 id 获取单条剪贴板项的完整内容（用于前端按需懒加载，避免在列表中
/// 把可能很大的 content/preview 全量塞进 DOM 造成主线程卡顿）。
///
/// 同时在历史和收藏列表中查找，命中则返回完整 ClipboardItem；找不到则返回 None。
#[tauri::command]
pub fn get_clipboard_content(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Option<ClipboardItem> {
    {
        let history = lock_or_recover(&state.history);
        if let Some(item) = history.iter().find(|it| it.id == id) {
            return Some(item.clone());
        }
    }

    // 收藏列表里也找一下（用户可能在收藏视图打开该项）
    let favorites = lock_or_recover(&state.favorites);
    favorites.iter().find(|it| it.id == id).cloned()
}

/// 判断 haystack 是否包含 needle（ASCII 大小写不敏感，非 ASCII 按字节精确匹配）。
///
/// 为了避开逐字节窗口扫描（以及 `to_lowercase()` 产生的巨额临时分配），
/// 这里优先走 std 的 SIMD/子串查找快速路径，只有确实需要大小写折叠时才回退：
/// 1. 关键词不含 ASCII 字母（纯中文、数字、符号等）：大小写折叠无意义，
///    直接 `contains`，由 std 用 memchr/Two-Way 加速。
/// 2. 关键词含 ASCII 字母：先精确匹配一次，命中即返回；未命中再回退到
///    不敏感扫描（典型场景是用户输入的大小写与正文不一致）。
fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if needle.len() > haystack.len() {
        return false;
    }

    // 快速路径 1：无需大小写折叠
    if !needle.bytes().any(|b| b.is_ascii_alphabetic()) {
        return haystack.contains(needle);
    }

    // 快速路径 2：大小写完全一致的情况（绝大多数命中都属于这种）
    if haystack.contains(needle) {
        return true;
    }

    // 回退：ASCII 大小写不敏感扫描
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// 按字节上限截断字符串，并保证截断点落在字符边界上（避免切片 panic）。
fn truncate_at_char_boundary(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// 把一组条目中命中关键词的 id 收集到 `ids` 中（用 `seen` 去重）。
///
/// `scan_limit_bytes` 是单条 content 的扫描上限：超出部分不参与检索，
/// 用于把单次搜索的最坏耗时钉在常数级。`preview` 本身很短，始终完整扫描。
fn collect_search_matches(
    items: &[ClipboardItem],
    needle: &str,
    scan_limit_bytes: usize,
    ids: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    for item in items {
        if seen.contains(&item.id) {
            continue;
        }
        let haystack = truncate_at_char_boundary(&item.content, scan_limit_bytes);
        if contains_ignore_ascii_case(haystack, needle)
            || contains_ignore_ascii_case(&item.preview, needle)
        {
            seen.insert(item.id.clone());
            ids.push(item.id.clone());
        }
    }
}

/// 在内存中全文检索剪贴板历史与收藏，返回命中的条目 id 列表。
///
/// 列表数据里文本类格式的 content 已被剥离（见 `to_list_item`），前端无法再
/// 本地做全文匹配，因此把检索下推到后端；只回传 id 集合，正文不出内存。
///
/// 扫描可能遍历大量超大正文，因此：单条按设置的上限截断，并放到
/// spawn_blocking 中执行，避免阻塞主线程。
#[tauri::command]
pub async fn search_clipboard_history(
    state: State<'_, Arc<AppState>>,
    query: String,
) -> Result<Vec<String>, String> {
    let needle = query.trim().to_string();
    if needle.is_empty() {
        return Ok(vec![]);
    }

    let scan_limit_bytes = *lock_or_recover(&state.search_scan_limit_bytes);
    let history = state.history.clone();
    let favorites = state.favorites.clone();

    tokio::task::spawn_blocking(move || {
        let mut ids: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        {
            let history = lock_or_recover(&history);
            collect_search_matches(&history, &needle, scan_limit_bytes, &mut ids, &mut seen);
        }
        {
            let favorites = lock_or_recover(&favorites);
            collect_search_matches(&favorites, &needle, scan_limit_bytes, &mut ids, &mut seen);
        }

        ids
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))
}

/// 更新搜索时单条内容的扫描上限（单位 KB）。
///
/// `None` / `0` 视为使用默认上限（1 MB）。为避免把上限设得过大导致搜索重新
/// 变卡，这里对传入值做了上限收敛。
#[tauri::command]
pub fn update_search_scan_limit_kb(
    state: State<'_, Arc<AppState>>,
    limit_kb: Option<usize>,
) -> Result<(), String> {
    const MAX_SCAN_LIMIT_KB: usize = 100 * 1024; // 100 MB

    let bytes = match limit_kb.filter(|kb| *kb > 0) {
        Some(kb) => kb.min(MAX_SCAN_LIMIT_KB).saturating_mul(1024),
        None => crate::DEFAULT_SEARCH_SCAN_LIMIT_BYTES,
    };

    let mut limit_lock = lock_or_recover(&state.search_scan_limit_bytes);
    *limit_lock = bytes;
    info!("Search scan limit updated to: {} bytes", bytes);
    Ok(())
}

#[tauri::command]
pub fn clear_history(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    // 0. 记录本次手动清空涉及的历史条目删除标记，保证多端同步能传播删除
    let deleted_ids: Vec<String> = lock_or_recover(&state.history)
        .iter()
        .map(|item| item.id.clone())
        .collect();
    if let Err(e) = state.datastore.record_history_deleted(&deleted_ids) {
        warn!("Failed to record history deletion tombstones: {}", e);
    }

    // 1. 同步清理数据库（清理对应的图片文件）
    state.datastore.clear_history()
        .map_err(|e| format!("Failed to clear database history: {}", e))?;

    // 2. 清理内存中的历史记录
    lock_or_recover(&state.history).clear();

    // 3. 同步 last_saved_history 缓存，防止 has_history_changed 误判
    state.datastore.reset_last_saved_history();

    Ok(())
}

#[tauri::command]
pub fn delete_clipboard_item(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    let datastore = &state.datastore;

    // 从历史表删除（不影响收藏表）
    datastore.delete_item(&id)?;
    // 记录删除标记，下次同步时把删除传播到其他端
    if let Err(e) = datastore.record_history_deleted(std::slice::from_ref(&id)) {
        warn!("Failed to record history deletion tombstone: {}", e);
    }

    // 从内存中的历史记录移除
    let history_to_save: Vec<ClipboardItem>;
    {
        let mut history_lock = lock_or_recover(&state.history);
        history_lock.retain(|item| item.id != id);
        history_to_save = history_lock.iter().map(|it| it.to_list_item()).collect();
        info!("Deleted clipboard item with id: {} from history", id);
    }

    // 发送全量状态给前端
    let app_handle = state.app_handle.clone();
    let payload = serde_json::json!({
        "type": "state-changed",
        "items": history_to_save
    });
    if let Err(e) = app_handle.emit("clipboard-update", &payload) {
        error!("Event emit error: {:?}", e);
    }

    Ok(())
}

#[tauri::command]
pub fn delete_favorite_item(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<(), String> {
    let datastore = &state.datastore;

    // 从收藏表取消收藏（不影响历史表）
    // 只标记不物理删除：内容留在收藏表里，误点一次还能原样恢复
    datastore.delete_favorite_item(&id)?;
    // 记录取消收藏标记，下次同步时把删除/取消收藏传播到其他端
    if let Err(e) = datastore.record_favorite_deleted(&id) {
        warn!("Failed to record favorite deletion tombstone: {}", e);
    }

    // 从内存中的收藏列表移除
    {
        let mut favorites_lock = lock_or_recover(&state.favorites);
        favorites_lock.retain(|item| item.id != id);
    }

    // 历史项的收藏态一并清掉：收藏视图里的「删除」等同「取消收藏」，
    // 不清的话历史视图里的实心爱心会一直留着
    {
        let mut history_lock = lock_or_recover(&state.history);
        if let Some(item) = history_lock.iter_mut().find(|item| item.id == id) {
            item.is_favorite = false;
        }
    }

    // 发送全量状态给前端（与 toggle_favorite 保持一致，
    // 否则别的窗口还留着旧的收藏态）
    let history_to_save: Vec<ClipboardItem> = {
        let history_lock = lock_or_recover(&state.history);
        history_lock.iter().map(|it| it.to_list_item()).collect()
    };
    let app_handle = state.app_handle.clone();
    let payload = serde_json::json!({
        "type": "state-changed",
        "items": history_to_save
    });
    if let Err(e) = app_handle.emit("clipboard-update", &payload) {
        error!("Event emit error: {:?}", e);
    }

    info!("Deleted favorite item with id: {}", id);
    Ok(())
}

#[tauri::command]
pub fn toggle_favorite(
    state: State<'_, Arc<AppState>>,
    id: String,
) -> Result<bool, String> {
    let datastore = &state.datastore;

    // 使用 datastore 切换收藏状态（在两个表之间复制/删除）
    let new_state = datastore.toggle_favorite(&id)?;
    // 取消收藏记录删除标记；重新收藏清除标记（新的收藏时间会覆盖旧删除标记）
    if new_state {
        if let Err(e) = datastore.clear_favorite_tombstone(&id) {
            warn!("Failed to clear favorite tombstone: {}", e);
        }
    } else if let Err(e) = datastore.record_favorite_deleted(&id) {
        warn!("Failed to record favorite deletion tombstone: {}", e);
    }

    // 更新内存中的历史记录状态
    {
        let mut history_lock = lock_or_recover(&state.history);
        if let Some(item) = history_lock.iter_mut().find(|item| item.id == id) {
            item.is_favorite = new_state;
        }
    }

    // 更新内存中的收藏列表
    {
        let mut favorites_lock = lock_or_recover(&state.favorites);
        if new_state {
            // 添加到收藏：从历史记录复制
            let history_lock = lock_or_recover(&state.history);
            if let Some(item) = history_lock.iter().find(|item| item.id == id) {
                if !favorites_lock.iter().any(|f| f.id == id) {
                    favorites_lock.push(item.clone());
                }
            } else if let Ok(Some(item)) = datastore.get_favorite_item(&id) {
                // 这条已经不在历史窗口里了（历史表按条数上限清理过），
                // 但内容还在收藏表里 —— 从那里取，别让内存里的收藏列表缺一条
                if !favorites_lock.iter().any(|f| f.id == id) {
                    favorites_lock.push(item);
                }
            }
        } else {
            // 从收藏移除
            favorites_lock.retain(|item| item.id != id);
        }
    }

    // 发送全量状态给前端
    let history_to_save: Vec<ClipboardItem> = state
        .history
        .lock()
        .unwrap()
        .iter()
        .map(|it| it.to_list_item())
        .collect();
    let app_handle = state.app_handle.clone();
    let payload = serde_json::json!({
        "type": "state-changed",
        "items": history_to_save
    });
    if let Err(e) = app_handle.emit("clipboard-update", &payload) {
        error!("Event emit error: {:?}", e);
    }

    info!("Toggled favorite for item {}: {}", id, new_state);
    Ok(new_state)
}

#[tauri::command]
pub fn get_favorite_items(
    state: State<'_, Arc<AppState>>,
) -> Vec<ClipboardItem> {
    state
        .favorites
        .lock()
        .unwrap()
        .iter()
        .map(|it| it.to_list_item())
        .collect()
}

#[tauri::command]
pub fn load_favorites_from_db(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ClipboardItem>, String> {
    let datastore = &state.datastore;
    // 刷新收藏列表就是一次「确认」：把已取消收藏的墓碑行真正删掉，
    // 收藏表里不留残留（恢复余地只保留到用户主动刷新为止）
    datastore.purge_unfavorited()?;
    let loaded_favorites = datastore.load_favorites()?;

    // 更新内存中的收藏列表（内存中保留完整内容，供懒加载使用）
    let mut favorites_lock = lock_or_recover(&state.favorites);
    *favorites_lock = loaded_favorites.clone();

    info!("Loaded {} favorites from database", loaded_favorites.len());

    // 返回给前端的列表只携带预览与元数据
    Ok(loaded_favorites
        .iter()
        .map(|it| it.to_list_item())
        .collect())
}

#[tauri::command]
pub async fn paste_to_active_window(
    _app_handle: AppHandle,
    _window: tauri::WebviewWindow,
    state: State<'_, Arc<AppState>>,
    content: String,
    format: String,
    _is_pinned: bool,
    // 可选参数：明确指定剪贴板内容类型，覆盖 format 字段
    // 用于前端已处理好格式转换的场景，如纯文本粘贴
    content_type: Option<String>,
) -> Result<(), String> {
    // 0. 先设置剪贴板忽略窗口，防止自身粘贴触发 on_clipboard_change 重复入库
    set_clipboard_ignore_for(800);

    // 1. 计算 Hash
    let hash = ClipboardManager::generate_hash(content.as_bytes());
    {
        // 这里假设 LAST_HASH 是个全局 Mutex
        let mut last_hash_lock = lock_or_recover(&LAST_HASH);
        *last_hash_lock = hash.clone();
    }

    // 2. 写入剪贴板 (在新线程执行)
    let format_clone = format.clone();

    // 对于图片格式，需要先读取图片数据（使用缓存的 DataStore）
    // 同步 I/O 必须放在 spawn_blocking 中，避免阻塞 Tokio runtime
    let image_data: Option<Vec<u8>> = if format == "image" {
        let datastore = state.datastore.clone();
        let content_clone = content.clone();
        Some(tokio::task::spawn_blocking(move || {
            datastore.load_image(&content_clone)
        })
        .await
        .map_err(|e| format!("Task join error: {}", e))??)
    } else {
        None
    };

    // 对于 markdown 格式，需要将原始文本转换为 HTML
    let content_for_clipboard = if format == "markdown" {
        markdown_to_html(&content).unwrap_or(content.clone())
    } else {
        content.clone()
    };

    // 处理 docx 格式：如果 content_type 是 "docx" 且 format 是 "markdown"，使用 pandoc 转换
    if content_type.as_deref() == Some("docx") && format == "markdown" {
        // 使用 pandoc 转换 markdown 到 docx，支持模板路径
        // 模板路径可以通过 content_type 传递，格式为 "docx:template_path"
        let template_path = content_type.as_ref()
            .and_then(|ct| ct.strip_prefix("docx:"))
            .filter(|t| !t.is_empty());
        let docx_path = markdown_to_docx_with_pandoc(&content, template_path).await?;

        // 更新 hash
        let docx_bytes = read_file_to_bytes(&docx_path)?;
        let docx_hash = ClipboardManager::generate_hash(&docx_bytes);
        {
            let mut last_hash_lock = lock_or_recover(&LAST_HASH);
            *last_hash_lock = docx_hash;
        }

        // 检查前台是否是 Word 或 WPS，如果是则使用 COM 插入
        if crate::generators::office_automation::is_com_automation_available() {
            match crate::generators::office_automation::insert_docx_into_office(&docx_path) {
                Ok(msg) => {
                    info!("Office 自动化结果: {}", msg);
                    // 如果成功插入到 Office，直接返回
                    if msg.contains("successfully") {
                        return Ok(());
                    }
                    // 否则使用剪贴板 fallback
                }
                Err(e) => {
                    error!("Office 自动化失败: {:?}", e);
                    // 继续执行剪贴板 fallback
                }
            }
        }

        // 使用剪贴板作为 fallback（将文件路径放入剪贴板）
        let docx_path_str = docx_path.to_string_lossy().to_string();
        let clipboard_handle = thread::spawn(move || -> Result<(), String> {
            let ctx = ClipboardContext::new().map_err(|e| {
                eprintln!("[ERROR] 剪贴板上下文创建失败: {}", e);
                e.to_string()
            })?;

            ctx.set_files(vec![docx_path_str])
                .map_err(|e| format!("设置剪贴板文件失败: {:?}", e))
        });

        // 等待剪贴板写入完成
        if let Err(e) = clipboard_handle
            .join()
            .map_err(|_| "剪贴板线程 Panic".to_string())?
        {
            return Err(format!("剪贴板操作失败: {}", e));
        }

        // 继续执行粘贴操作
        return execute_paste().await;
    }

    // 确定剪贴板内容类型（优先使用 content_type 参数，否则根据 format 判断）
    let clipboard_type = content_type.unwrap_or_else(|| {
        match format_clone.as_str() {
            "image" => "image".to_string(),
            "html" | "markdown" => "html".to_string(),
            "rtf" => "rtf".to_string(),
            _ => "text".to_string(),
        }
    });

    let clipboard_handle = thread::spawn(move || -> Result<(), String> {
        // 创建上下文
        let ctx = ClipboardContext::new().map_err(|e| {
            eprintln!("[ERROR] 剪贴板上下文创建失败: {}", e);
            e.to_string()
        })?;

        let res: Result<(), String> = match clipboard_type.as_str() {
            "image" => {
                // 从预先读取的数据加载图片
                if let Some(data) = image_data {
                    // 使用 RustImageData::from_bytes 加载图片
                    let img = RustImageData::from_bytes(&data)
                        .map_err(|e| format!("Image load error: {:?}", e))?;
                    ctx.set_image(img)
                        .map_err(|e| format!("Set image error: {:?}", e))?;
                    Ok(())
                } else {
                    Err("No image data".to_string())
                }
            }
            "html" => {
                // 同时写入 HTML 与纯文本，目标应用不支持富文本时自动回退纯文本
                let plain_text = nanohtml2text::html2text(&content_for_clipboard);
                let contents =
                    build_clipboard_contents("html", content_for_clipboard, plain_text);
                ctx.set(contents)
                    .map_err(|e| format!("Set HTML error: {:?}", e))
            }
            "rtf" => {
                // 同时写入 RTF 与纯文本，目标应用不支持富文本时自动回退纯文本
                let plain_text = rtf_to_plain_text(&content_for_clipboard);
                let contents =
                    build_clipboard_contents("rtf", content_for_clipboard, plain_text);
                ctx.set(contents)
                    .map_err(|e| format!("Set RTF error: {:?}", e))
            }
            _ => {
                // text 或 plain 都按纯文本处理
                ctx.set_text(content_for_clipboard)
                    .map_err(|e| format!("Set text error: {:?}", e))
            }
        };

        res
    });

    // 等待剪贴板写入完成
    if let Err(e) = clipboard_handle
        .join()
        .map_err(|_| "剪贴板线程 Panic".to_string())?
    {
        return Err(format!("剪贴板操作失败: {}", e));
    }

    // 执行粘贴操作
    execute_paste().await
}

/// 全局互斥锁：保证 `execute_paste` 的按键序列不会与其它粘贴调用并发。
///
/// 背景：Enigo 在不同线程下创建的实例共享同一份底层 OS 键盘状态。
/// 如果两个 `execute_paste` 并发执行（比如快速连按 Ctrl+1 / Ctrl+2），
/// 第二个调用的 `key_down(Control)` 可能与第一个调用的 `key_up(Control)`
/// 交错，导致最终只有单独的 V 被发送（看起来就是"按出来单独的 v"）。
/// 修复：所有粘贴按键模拟必须串行执行。
static PASTE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 执行粘贴操作（模拟 Ctrl+V / Cmd+V）
///
/// 注意：本函数持有全局 `PASTE_LOCK`，确保任何时刻只有一个按键序列在执行。
/// 在持有锁期间，OS 级别的 Ctrl/Cmd + V 不会被其它粘贴调用打断。
async fn execute_paste() -> Result<(), String> {
    // 阻塞等到锁：上一个粘贴（如果有）完全结束后才开始新的。
    let _guard = PASTE_LOCK.lock().unwrap_or_else(|p| p.into_inner());

    // 模拟组合键 (增强版)
    let paste_handle = thread::spawn(move || {
        let mut enigo = Enigo::new();

        // 再次短暂等待，确保 Enigo 初始化完成
        thread::sleep(Duration::from_millis(50));

        #[cfg(target_os = "macos")]
        {
            // 按下 Command
            enigo.key_down(Key::Meta);
            thread::sleep(Duration::from_millis(50)); // 给系统一点反应时间

            // 点击 V
            enigo.key_click(Key::Layout('v'));
            thread::sleep(Duration::from_millis(50));

            // 松开 Command
            enigo.key_up(Key::Meta);
        }

        #[cfg(not(target_os = "macos"))]
        {
            // 按下 Control
            enigo.key_down(Key::Control);
            thread::sleep(Duration::from_millis(50)); // Windows 可能需要更长的按键响应时间

            // 点击 V (使用 Raw keycode 0x56 = 'V' key，避免大小写问题)
            enigo.key_click(Key::Raw(0x56));
            thread::sleep(Duration::from_millis(50));

            // 松开 Control
            enigo.key_up(Key::Control);
        }
    });

    // 等待按键线程结束
    if let Err(_) = paste_handle.join() {
        eprintln!("[ERROR] 按键模拟线程崩溃 (Panic)");
        return Err("按键模拟失败".to_string());
    }

    // 粘贴完成后，设置剪贴板忽略时间（防止 Word/WPS 自动转换格式后触发新记录）
    // 忽略 1000ms，确保 Word 生成的 RTF 不会被误记录
    set_clipboard_ignore_for(1000);

    // _guard 在这里 drop，释放锁给下一次粘贴
    Ok(())
}

/// 按历史序数粘贴指定索引的剪贴板项，不改变剪贴板历史排序。
///
/// 与 `paste_to_active_window` 不同：本命令不会在粘贴完成后将该项
/// 重新置顶（即使原 watcher 在短时间窗口内偶然触发，也不会影响）。
///
/// `index`: 历史中的 0-based 序号（与 `get_clipboard_history` 返回顺序一致）。
/// `modifier_kind`: "ctrl" / "num" / "none" — 仅用于日志和后续可扩展语义。
#[tauri::command]
pub async fn paste_clipboard_item_at_index(
    state: State<'_, Arc<AppState>>,
    index: usize,
    modifier_kind: Option<String>,
) -> Result<(), String> {
    // 1. 取历史中的目标项（克隆出来，避免后续锁内长时间操作）
    let item = {
        let history_lock = lock_or_recover(&state.history);
        if history_lock.is_empty() {
            return Err("剪贴板历史为空".to_string());
        }
        if index >= history_lock.len() {
            return Err(format!(
                "索引越界：index={}, history_len={}",
                index,
                history_lock.len()
            ));
        }
        history_lock[index].clone()
    };

    let content = item.content.clone();
    let format_str = item.format.as_str().to_string();

    // 2. 复用现有的 paste_to_active_window 路径，但通过一个独立的"忽略窗口"
    //    防止 watcher 在粘贴后将该项重新插入到历史顶部。
    //
    //    paste_to_active_window 内部会在写入剪贴板前/后各 set_clipboard_ignore_for 一次。
    //    我们在外面把窗口延长到 3000ms，覆盖大多数情况下 watcher 的延迟触发，
    //    保证历史中该项的位置不会被刷新。
    set_clipboard_ignore_for(3000);

    // 调用现有的粘贴逻辑（写入剪贴板 + 模拟 Ctrl+V）
    paste_to_active_window_inner(
        state,
        content,
        format_str,
        None,                 // 不指定 content_type，按 format 推断
    )
    .await?;

    info!(
        "粘贴历史项 index={}, modifier={:?}, 长度 {}",
        index,
        modifier_kind,
        item.preview.len()
    );

    // 3. 再延长一次忽略窗口，覆盖 Ctrl+V 之后的延迟 watcher 事件
    set_clipboard_ignore_for(3000);
    Ok(())
}

/// 轮转粘贴：从历史第 1 项开始，按调用顺序依次粘贴下一项，
/// 走到末尾后回到第 1 项循环。不改变历史排序。
///
/// 索引保存在全局 `ROTATING_PASTE_LAST_INDEX` 中，跨调用累积：
/// - `usize::MAX` 表示尚未粘贴过，下一次粘贴使用索引 0（最新一项）。
/// - 其它情况下使用 `(last + 1) % len`。
#[tauri::command]
pub async fn paste_clipboard_item_rotating(
    state: State<'_, Arc<AppState>>,
) -> Result<usize, String> {
    // 计算下一项索引
    let next_index = {
        let history_lock = lock_or_recover(&state.history);
        let len = history_lock.len();
        if len == 0 {
            return Err("剪贴板历史为空".to_string());
        }
        let mut last_lock = lock_or_recover(&ROTATING_PASTE_LAST_INDEX);
        let next = if *last_lock == usize::MAX {
            0
        } else {
            (*last_lock + 1) % len
        };
        *last_lock = next;
        next
    };

    info!("轮转粘贴: 选中 index={}", next_index);

    // 复用按序粘贴逻辑（不改变历史排序）
    paste_clipboard_item_at_index(state, next_index, Some("rotating".to_string())).await?;
    Ok(next_index)
}

/// 一键清理轮转粘贴的进度（下次按下从第 1 项开始）。
#[tauri::command]
pub fn reset_rotating_paste() -> Result<(), String> {
    let mut last_lock = lock_or_recover(&ROTATING_PASTE_LAST_INDEX);
    *last_lock = usize::MAX;
    info!("轮转粘贴进度已重置");
    Ok(())
}

/// 统一注册/重新注册快捷粘贴快捷键。
///
/// 由前端在启动和设置变更时调用一次性 invoke，避免前端多次调用
/// `register_global_shortcut` 时产生的竞态和重复事件。
///
/// 输入：
/// - `quick_paste_mode`: "ctrl" | "num" | "none"
/// - `rotating_shortcut`: 可选的轮转粘贴快捷键字符串（空 = 不启用）
///
/// 行为：
/// 1. 先按 mode 注册 Ctrl+1..9 或 Numpad1..9，对应 action "quick_paste_{1..9}"。
/// 2. 如果 rotating_shortcut 非空，注册它对应 action "rotating_paste"。
/// 3. 同一个 action 重复注册会自动先注销旧的。
#[tauri::command]
pub async fn setup_quick_paste_shortcuts(
    app_handle: AppHandle,
    quick_paste_mode: Option<String>,
    rotating_shortcut: Option<String>,
) -> Result<(), String> {
    use tauri::Emitter;

    let mode = quick_paste_mode.as_deref().unwrap_or("ctrl");
    info!(
        "[setup_quick_paste] mode={:?}, rotating={:?}",
        quick_paste_mode, rotating_shortcut
    );

    let global_shortcut = app_handle.global_shortcut();

    // 1. 先注销旧的 quick_paste_* 和 rotating_paste（不碰 toggle/function_paste）
    for i in 1..=9 {
        let action = format!("quick_paste_{}", i);
        // 通过 SHORTCUT_ACTION_MAP 反查快捷键字符串
        let shortcut_to_remove: Option<String> = {
            let map = lock_or_recover(&SHORTCUT_ACTION_MAP);
            map.iter()
                .find_map(|(k, v)| if v == &action { Some(k.clone()) } else { None })
        };
        if let Some(sc) = shortcut_to_remove {
            if let Ok(parsed) = parse_shortcut(&sc) {
                let _ = global_shortcut.unregister(parsed);
            }
            lock_or_recover(&SHORTCUT_ACTION_MAP).remove(&sc);
        }
    }
    {
        let map = lock_or_recover(&SHORTCUT_ACTION_MAP);
        if let Some(sc) = map
            .iter()
            .find_map(|(k, v)| if v == "rotating_paste" { Some(k.clone()) } else { None })
        {
            drop(map);
            if let Ok(parsed) = parse_shortcut(&sc) {
                let _ = global_shortcut.unregister(parsed);
            }
            lock_or_recover(&SHORTCUT_ACTION_MAP).remove(&sc);
        }
    }

    // 2. 注册序号粘贴快捷键
    let shortcut_strs: Vec<String> = match mode {
        "ctrl" => (1..=9).map(|i| format!("Ctrl+{}", i)).collect(),
        "num" => (1..=9).map(|i| format!("Numpad{}", i)).collect(),
        _ => Vec::new(),
    };

    for (i, shortcut) in shortcut_strs.iter().enumerate() {
        let index = i;
        let action = format!("quick_paste_{}", i + 1);

        let app_handle_for_cb = app_handle.clone();
        let action_for_cb = action.clone();

        let shortcut_parsed = parse_shortcut(shortcut)?;

        // 如果已经在 SHORTCUT_ACTION_MAP 中（即旧的 toggle 等快捷键），
        // 跳过避免误删；但 quick_paste 相关的我们已经在上面注销了。
        global_shortcut
            .on_shortcut(shortcut_parsed, move |_app, _shortcut, _event| {
                info!("[shortcut] 触发 quick_paste: action={}", action_for_cb);
                let _ = app_handle_for_cb
                    .emit(&format!("shortcut-{}", action_for_cb), index as i64);
            })
            .map_err(|e| format!("Failed to register '{}': {:?}", shortcut, e))?;

        SHORTCUT_ACTION_MAP
            .lock()
            .unwrap()
            .insert(shortcut.clone(), action.clone());

        info!("[setup_quick_paste] 注册: {} -> {}", shortcut, action);
    }

    // 3. 注册轮转粘贴快捷键
    if let Some(rotating) = rotating_shortcut.as_ref() {
        let rotating = rotating.trim();
        if !rotating.is_empty() {
            let app_handle_for_cb = app_handle.clone();
            let shortcut_parsed: Shortcut = rotating.parse().map_err(|e| {
                format!("Failed to parse rotating shortcut '{}': {:?}", rotating, e)
            })?;

            global_shortcut
                .on_shortcut(shortcut_parsed, move |_app, _shortcut, _event| {
                    info!("[shortcut] 触发 rotating_paste");
                    let _ = app_handle_for_cb.emit("shortcut-rotating_paste", ());
                })
                .map_err(|e| format!("Failed to register rotating shortcut '{}': {:?}", rotating, e))?;

            SHORTCUT_ACTION_MAP
                .lock()
                .unwrap()
                .insert(rotating.to_string(), "rotating_paste".to_string());

            info!("[setup_quick_paste] 注册: {} -> rotating_paste", rotating);
        }
    }

    info!(
        "[setup_quick_paste] 完成: mode={}, count={}",
        mode,
        shortcut_strs.len()
    );
    Ok(())
}

/// `paste_to_active_window` 的内部实现，不通过 Tauri 命令直接接受 String 参数。
/// 方便 `paste_clipboard_item_at_index` 复用同样的剪贴板写入与按键模拟逻辑。
async fn paste_to_active_window_inner(
    state: State<'_, Arc<AppState>>,
    content: String,
    format: String,
    content_type: Option<String>,
) -> Result<(), String> {
    // 计算 hash 并写入 LAST_HASH（与原 paste_to_active_window 一致）
    let hash = ClipboardManager::generate_hash(content.as_bytes());
    {
        let mut last_hash_lock = lock_or_recover(&LAST_HASH);
        *last_hash_lock = hash;
    }

    let format_clone = format.clone();

    // 图片格式：预读取图片字节
    let image_data: Option<Vec<u8>> = if format == "image" {
        let datastore = state.datastore.clone();
        let content_clone = content.clone();
        Some(
            tokio::task::spawn_blocking(move || datastore.load_image(&content_clone))
                .await
                .map_err(|e| format!("Task join error: {}", e))??,
        )
    } else {
        None
    };

    // markdown -> html
    let content_for_clipboard = if format == "markdown" {
        markdown_to_html(&content).unwrap_or(content.clone())
    } else {
        content.clone()
    };

    // 注意：快速粘贴路径下忽略 docx（Pandoc）选项，避免在快捷键路径上
    // 触发耗时的 pandoc 转换；docx 选项仅在前端主动调用 paste_to_active_window 时生效。

    let clipboard_type = content_type.unwrap_or_else(|| match format_clone.as_str() {
        "image" => "image".to_string(),
        "html" | "markdown" => "html".to_string(),
        "rtf" => "rtf".to_string(),
        _ => "text".to_string(),
    });

    let clipboard_handle = thread::spawn(move || -> Result<(), String> {
        let ctx = ClipboardContext::new().map_err(|e| e.to_string())?;

        let res: Result<(), String> = match clipboard_type.as_str() {
            "image" => {
                if let Some(data) = image_data {
                    let img = RustImageData::from_bytes(&data)
                        .map_err(|e| format!("Image load error: {:?}", e))?;
                    ctx.set_image(img)
                        .map_err(|e| format!("Set image error: {:?}", e))?;
                    Ok(())
                } else {
                    Err("No image data".to_string())
                }
            }
            "html" => {
                let plain_text = nanohtml2text::html2text(&content_for_clipboard);
                let contents = build_clipboard_contents("html", content_for_clipboard, plain_text);
                ctx.set(contents)
                    .map_err(|e| format!("Set HTML error: {:?}", e))
            }
            "rtf" => {
                let plain_text = rtf_to_plain_text(&content_for_clipboard);
                let contents = build_clipboard_contents("rtf", content_for_clipboard, plain_text);
                ctx.set(contents)
                    .map_err(|e| format!("Set RTF error: {:?}", e))
            }
            _ => ctx
                .set_text(content_for_clipboard)
                .map_err(|e| format!("Set text error: {:?}", e)),
        };

        res
    });

    if let Err(e) = clipboard_handle
        .join()
        .map_err(|_| "剪贴板线程 Panic".to_string())?
    {
        return Err(format!("剪贴板操作失败: {}", e));
    }

    execute_paste().await
}

#[tauri::command]
pub async fn html_to_text(html: String) -> String {
    nanohtml2text::html2text(&html)
}

#[tauri::command]
pub async fn markdown_to_html_command(markdown: String) -> String {
    // 直接尝试解析 markdown，如果解析器生成有效 HTML 则返回
    // 否则返回 fallback
    let doc = crate::core::markdown_parser::parse(&markdown);
    let generator = crate::generators::html_generator::HtmlGenerator;
    let html = generator.generate(&doc);

    // 检查生成的 HTML 是否有效（包含实际的 HTML 标签）
    if html.contains('<') && html.contains('>') {
        html
    } else {
        // Fallback: 将原始内容用 <p> 包裹
        format!("<p>{}</p>", html_escape(&markdown))
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[tauri::command]
pub async fn update_global_last_hash(hash: String) -> Result<(), String> {
    // 更新全局的LAST_HASH变量
    let mut last_hash_lock = lock_or_recover(&LAST_HASH);
    *last_hash_lock = hash;
    info!("Updated global last hash");
    Ok(())
}

#[tauri::command]
pub fn apply_no_activate_style() {
    #[cfg(target_os = "windows")]
    {
        // 从全局APP_HANDLE获取主窗口
        let app_handle_lock = lock_or_recover(&APP_HANDLE);
        if let Some(app_handle) = &*app_handle_lock {
            if let Some(window) = app_handle.get_webview_window("main") {
                if let Ok(hwnd) = window.hwnd() {
                    let hwnd = HWND(hwnd.0 as isize as _);
                    unsafe {
                        // 获取当前样式
                        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        // 追加 WS_EX_NOACTIVATE (不激活) 和 WS_EX_TOPMOST (置顶)
                        // 这样点击窗口内容时，焦点依然保留在之前的应用上
                        let new_style =
                            style | (WS_EX_NOACTIVATE.0 as isize) | (WS_EX_TOPMOST.0 as isize);
                        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);
                        info!(
                            "Window style updated to: {:x}, WS_EX_NOACTIVATE: {:x}, WS_EX_TOPMOST: {:x}",
                            new_style, WS_EX_NOACTIVATE.0, WS_EX_TOPMOST.0
                        );
                    }
                }
            }
        }
    }
    // macOS 需要在创建窗口时设置 NSPanel 属性，Tauri 默认支持不好，可能需要 Objective-C 混编
    // 这里主要演示 Windows 方案
}

/// 强制把主窗口置顶（SetWindowPos(HWND_TOPMOST)）。
///
/// 适用于以下场景：
/// 1. toggleWindowVisibility 调用 show() 之后，确保窗口回到 TOPMOST Z 序
/// 2. 直接通过 set_window_focusable_raw 改过 ex-style 后，tao 内部的
///    ALWAYS_ON_TOP 状态没变，apply_diff 不会主动调 SetWindowPos(HWND_TOPMOST)
///    导致窗口被其它窗口盖住
/// 3. 其它任何会丢失 Z 序的边界情况
///
/// 注意：本应用窗口始终置顶（tauri.conf.json: alwaysOnTop: true）。
/// 与 WINDOW_PIN_STATE 解耦——pin 只控制"点击外部自动关闭"，不影响置顶。
#[tauri::command]
pub fn ensure_window_topmost() {
    #[cfg(target_os = "windows")]
    {
        let app_handle_lock = lock_or_recover(&APP_HANDLE);
        if let Some(app_handle) = &*app_handle_lock {
            if let Some(window) = app_handle.get_webview_window("main") {
                if let Ok(hwnd) = window.hwnd() {
                    let hwnd = HWND(hwnd.0 as isize as _);
                    unsafe {
                        // 直接调 windows crate 的底层 API，绕过 Param trait 限制
                        let result = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE,
                        );
                        let _ = result;
                    }
                }
            }
        }
    }
}

/// 直接在 Win32 层设置窗口是否可激活（toggle WS_EX_NOACTIVATE），
/// 完全绕过 tao 的 apply_diff 状态机。
///
/// 实现要点：
/// - focusable=true 时，从 ex-style 中移除 WS_EX_NOACTIVATE，保留 WS_EX_TOPMOST
/// - focusable=false 时，向 ex-style 中加入 WS_EX_NOACTIVATE 和 WS_EX_TOPMOST
/// - **任何调用都额外调一次 SetWindowPos(HWND_TOPMOST)**，强制窗口
///   重新进入 TOPMOST Z 序。这是因为：
///   1. set_focusable 直接 SetWindowLongPtrW 改 ex-style 时没有触发
///      tao 的 SetWindowPos 路径，可能丢失 Z 序；
///   2. update_window_pin_state 的 set_always_on_top 在 tao 内部走
///      apply_diff，但因为我们直接改过 ex-style，tao 内部 diff 为空，
///      不会再调 SetWindowPos(HWND_TOPMOST)，导致窗口被其它窗口遮住。
///
/// 为什么不用 Tauri 自身的 appWindow.setFocusable(...)：
/// tao 在 set_focusable 内部用 apply_diff 把整个 ex-style 整体重写
/// （SetWindowLongW(GWL_EXSTYLE, ...)）。WebView2 在某些时序下会
/// 触发自身的 focus 处理逻辑，与 tao 的状态产生竞争，导致：
/// 1) 失焦路径后 setFocusable(false) 不再生效；
/// 2) 整个窗口的全局快捷键路由被卡住。
/// 直接调 Win32 API 可以避开这条链路，并且幂等。
#[tauri::command]
pub fn set_window_focusable_raw(focusable: bool) {
    #[cfg(target_os = "windows")]
    {
        let app_handle_lock = lock_or_recover(&APP_HANDLE);
        if let Some(app_handle) = &*app_handle_lock {
            if let Some(window) = app_handle.get_webview_window("main") {
                if let Ok(hwnd) = window.hwnd() {
                    let hwnd = HWND(hwnd.0 as isize as _);
                    unsafe {
                        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        let new_style = if focusable {
                            // 移除 WS_EX_NOACTIVATE，但保留 WS_EX_TOPMOST
                            style & !(WS_EX_NOACTIVATE.0 as isize)
                        } else {
                            // 加上 WS_EX_NOACTIVATE 和 WS_EX_TOPMOST
                            style | (WS_EX_NOACTIVATE.0 as isize) | (WS_EX_TOPMOST.0 as isize)
                        };

                        if new_style != style {
                            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);
                            info!(
                                "set_window_focusable_raw: focusable={}, ex_style: {:x} -> {:x}",
                                focusable, style, new_style
                            );
                        }

                        // 关键修复：强制把窗口重新置顶。无论 focusable 如何，
                        // 只要调用本函数都确保一次 SetWindowPos(HWND_TOPMOST)，
                        // 避免 Z 序被其它窗口抢走。
                        let result = windows::Win32::UI::WindowsAndMessaging::SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE,
                        );
                        let _ = result;
                    }
                }
            }
        }
    }
}

#[tauri::command]
pub async fn update_window_pin_state(
    state: State<'_, Arc<AppState>>,
    is_pinned: bool,
) -> Result<(), String> {
    // 关键修复：pin 状态只控制"点击窗口外部是否自动关闭窗口"，
    // **不**控制窗口置顶——窗口永远置顶（alwaysOnTop: true in tauri.conf.json）。
    //
    // 之前错误地把 pin 状态与 set_always_on_top 耦合：pin=false 时会把
    // 窗口从 TOPMOST 移除，导致窗口被其它应用盖住。
    //
    // 这里只更新全局状态供 mouse_listener.rs 等模块读取。
    {
        let mut pin_state_lock = lock_or_recover(&WINDOW_PIN_STATE);
        *pin_state_lock = is_pinned;
    }

    info!("Updated global window pin state to: {}", is_pinned);

    // 落盘，供下次启动（含开机自启动）沿用上次的选择；写失败不影响本次切换
    let datastore = state.datastore.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Err(e) = datastore.save_window_pinned(is_pinned) {
            warn!("Failed to persist window pin state: {}", e);
        }
    })
    .await;

    Ok(())
}

/// 获取窗口 pin 状态（启动时已按上次退出时的状态恢复）
#[tauri::command]
pub fn get_window_pin_state() -> Result<bool, String> {
    let pin_state_lock = WINDOW_PIN_STATE.lock().map_err(|e| e.to_string())?;
    Ok(*pin_state_lock)
}

#[tauri::command]
pub async fn copy_to_clipboard_no_history(content: String, format: String) -> Result<(), String> {
    // 计算内容的hash
    let hash = ClipboardManager::generate_hash(content.as_bytes());
    // 更新全局的LAST_HASH变量
    let mut last_hash_lock = lock_or_recover(&LAST_HASH);
    *last_hash_lock = hash.clone();

    // 对于 markdown 格式，需要将原始文本转换为 HTML
    let content_for_clipboard = if format == "markdown" {
        markdown_to_html(&content).unwrap_or(content.clone())
    } else {
        content
    };

    // 直接复制内容到剪贴板
    let ctx = ClipboardContext::new()
        .map_err(|e| format!("Failed to init clipboard context: {:?}", e))?;

    // 根据格式复制内容
    match format.as_str() {
        "html" | "markdown" => {
            // 同时写入 HTML 与纯文本，目标应用不支持富文本时自动回退纯文本
            let plain_text = nanohtml2text::html2text(&content_for_clipboard);
            let contents =
                build_clipboard_contents("html", content_for_clipboard, plain_text);
            ctx.set(contents)
                .map_err(|e| format!("Failed to set clipboard html: {:?}", e))?;
        }
        _ => {
            ctx.set_text(content_for_clipboard)
                .map_err(|e| format!("Failed to set clipboard text: {:?}", e))?;
        }
    }

    // 复制完成后，设置剪贴板忽略时间（防止某些应用自动转换格式后触发新记录）
    set_clipboard_ignore_for(500);

    Ok(())
}

#[tauri::command]
pub async fn print_message(_message: String) -> Result<(), String> {
    // 静默处理，不输出日志
    Ok(())
}

/// 构建剪贴板多格式内容：富文本格式 + 纯文本回退
/// 目标应用（如记事本）不支持富文本时，会自动使用纯文本格式粘贴
#[cfg(target_os = "windows")]
fn build_clipboard_contents(
    clipboard_type: &str,
    rich_content: String,
    plain_text: String,
) -> Vec<ClipboardContent> {
    match clipboard_type {
        "html" => vec![
            ClipboardContent::Text(plain_text),
            ClipboardContent::Html(plain_html_to_cf_html(&rich_content)),
        ],
        "rtf" => vec![
            ClipboardContent::Text(plain_text),
            ClipboardContent::Rtf(rich_content),
        ],
        _ => vec![ClipboardContent::Text(rich_content)],
    }
}

#[cfg(not(target_os = "windows"))]
fn build_clipboard_contents(
    clipboard_type: &str,
    rich_content: String,
    _plain_text: String,
) -> Vec<ClipboardContent> {
    match clipboard_type {
        "html" => vec![ClipboardContent::Html(rich_content)],
        "rtf" => vec![ClipboardContent::Rtf(rich_content)],
        _ => vec![ClipboardContent::Text(rich_content)],
    }
}

/// 将普通 HTML 包装为 Windows CF_HTML 格式（带 Version/StartHTML/EndHTML/StartFragment/EndFragment 头）
/// clipboard-rs 的 ClipboardContent::Html 写入时不做此转换，需自行处理
/// 实现参照 clipboard-rs 0.3.2 win.rs 的 plain_html_to_cf_html
#[cfg(target_os = "windows")]
fn plain_html_to_cf_html(fragment: &str) -> String {
    const POS_PLACEHOLDER: &str = "0000000000";

    let mut buffer = String::new();

    let mut write_header = |key: &str, value: &str| {
        buffer.reserve(key.len() + value.len() + ":\r\n".len());
        buffer.push_str(key);
        buffer.push(':');
        let value_pos = buffer.len();
        buffer.push_str(value);
        buffer.push_str("\r\n");
        value_pos
    };

    write_header("Version", "0.9");

    let start_html_header_value_pos = write_header("StartHTML", POS_PLACEHOLDER);
    let end_html_header_value_pos = write_header("EndHTML", POS_PLACEHOLDER);
    let start_fragment_header_value_pos = write_header("StartFragment", POS_PLACEHOLDER);
    let end_fragment_header_value_pos = write_header("EndFragment", POS_PLACEHOLDER);

    let start_html_pos = buffer.len();
    if !fragment.starts_with("<html>") {
        buffer.push_str("<html>\r\n<body>\r\n<!--StartFragment-->");
    }

    let start_fragment_pos = buffer.len();
    buffer.push_str(fragment);

    let end_fragment_pos = buffer.len();
    if !fragment.ends_with("</html>") {
        buffer.push_str("<!--EndFragment-->\r\n</body>\r\n</html>");
    }

    let end_html_pos = buffer.len();

    let mut replace_placeholder = |value_begin_idx: usize, header_value: &str| {
        let value_end_idx = value_begin_idx + POS_PLACEHOLDER.len();
        buffer.replace_range(value_begin_idx..value_end_idx, header_value);
    };

    replace_placeholder(start_html_header_value_pos, &format!("{start_html_pos:0>10}"));
    replace_placeholder(end_html_header_value_pos, &format!("{end_html_pos:0>10}"));
    replace_placeholder(
        start_fragment_header_value_pos,
        &format!("{start_fragment_pos:0>10}"),
    );
    replace_placeholder(
        end_fragment_header_value_pos,
        &format!("{end_fragment_pos:0>10}"),
    );

    buffer
}

/// 从 RTF 中提取纯文本（作为不支持富文本目标应用的回退内容）
/// 处理：控制字跳过、\par/\line/\tab、\'hh 十六进制字节（按 \ansicpg 代码页解码）、
/// \uN Unicode 转义，以及 {\fonttbl}、{\colortbl} 等元数据组的整组跳过
fn rtf_to_plain_text(rtf: &str) -> String {
    let mut out = String::new();
    let mut ansi_bytes: Vec<u8> = Vec::new(); // 连续的 \'hh 字节缓存，按文档代码页解码
    let mut encoding: &'static encoding_rs::Encoding = encoding_rs::WINDOWS_1252;
    let mut depth: usize = 0; // 当前大括号嵌套深度
    let mut skip_until_depth: Option<usize> = None; // 需要整组跳过的元数据组

    fn flush_ansi(
        out: &mut String,
        buf: &mut Vec<u8>,
        encoding: &'static encoding_rs::Encoding,
    ) {
        if !buf.is_empty() {
            let (decoded, _, _) = encoding.decode(buf);
            out.push_str(&decoded);
            buf.clear();
        }
    }

    let mut chars = rtf.chars().peekable();

    while let Some(c) = chars.next() {
        // 处于需要跳过的元数据组中：只跟踪括号配对
        if let Some(sd) = skip_until_depth {
            match c {
                '{' => depth += 1,
                '}' => {
                    if depth > 0 {
                        depth -= 1;
                    }
                    // 目的地所在组闭合（嵌套子组闭合不结束跳过）
                    if depth < sd {
                        skip_until_depth = None;
                    }
                }
                _ => {}
            }
            continue;
        }

        match c {
            '{' => depth += 1,
            '}' => {
                if depth > 0 {
                    depth -= 1;
                }
            }
            '\\' => {
                match chars.peek().copied() {
                    // 十六进制转义字节 \'hh
                    Some('\'') => {
                        chars.next();
                        let mut hex = String::new();
                        while hex.len() < 2 {
                            match chars.peek() {
                                Some(h) if h.is_ascii_hexdigit() => {
                                    hex.push(*h);
                                    chars.next();
                                }
                                _ => break,
                            }
                        }
                        if let Ok(b) = u8::from_str_radix(&hex, 16) {
                            ansi_bytes.push(b);
                        }
                    }
                    // 控制字 \word[N]
                    Some(c2) if c2.is_ascii_alphabetic() => {
                        let mut word = String::new();
                        while let Some(w) = chars.peek() {
                            if w.is_ascii_alphabetic() {
                                word.push(*w);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        // 可选数字参数（含负号）
                        let mut param: Option<i64> = None;
                        if chars
                            .peek()
                            .map_or(false, |p| p.is_ascii_digit() || *p == '-')
                        {
                            let mut num = String::new();
                            if chars.peek() == Some(&'-') {
                                num.push('-');
                                chars.next();
                            }
                            while let Some(d) = chars.peek() {
                                if d.is_ascii_digit() {
                                    num.push(*d);
                                    chars.next();
                                } else {
                                    break;
                                }
                            }
                            param = num.parse::<i64>().ok();
                        }
                        // 控制字后的单个空格为分隔符
                        if chars.peek() == Some(&' ') {
                            chars.next();
                        }

                        match word.as_str() {
                            "par" | "line" => {
                                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                out.push('\n');
                            }
                            "tab" => {
                                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                out.push('\t');
                            }
                            "emdash" => {
                                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                out.push('—');
                            }
                            "endash" => {
                                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                out.push('–');
                            }
                            "bullet" => {
                                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                out.push('•');
                            }
                            // \'hh 字节的解码代码页（如 936=GBK、950=Big5、65001=UTF-8）
                            "ansicpg" => {
                                if let Some(n) = param {
                                    encoding = match n {
                                        936 => encoding_rs::GBK,
                                        950 => encoding_rs::BIG5,
                                        65001 => encoding_rs::UTF_8,
                                        _ => encoding_rs::WINDOWS_1252,
                                    };
                                }
                            }
                            "lquote" => out.push('‘'),
                            "rquote" => out.push('’'),
                            "ldblquote" => out.push('“'),
                            "rdblquote" => out.push('”'),
                            "u" => {
                                if let Some(n) = param {
                                    flush_ansi(&mut out, &mut ansi_bytes, encoding);
                                    // \uN 的值为带符号 16 位码点
                                    if let Some(ch) = char::from_u32((n as i16) as u32) {
                                        out.push(ch);
                                    }
                                    // 跳过规范要求的回退字符（通常为 '?'）
                                    if chars.peek() == Some(&'?') {
                                        chars.next();
                                    }
                                }
                            }
                            // 元数据目的地：整组跳过
                            "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "object"
                            | "header" | "footer" | "headerl" | "headerr" | "footerl"
                            | "footerr" | "generator" | "themedata" | "colorschememapping"
                            | "datastore" | "listtable" | "listoverridetable" | "rsidtbl"
                            | "latentstyles" | "fldinst" | "xmlnstbl" | "pgptbl" | "panose" => {
                                skip_until_depth = Some(depth);
                            }
                            _ => {}
                        }
                    }
                    // 转义符号 \\ \{ \}
                    Some(c2 @ ('\\' | '{' | '}')) => {
                        chars.next();
                        flush_ansi(&mut out, &mut ansi_bytes, encoding);
                        out.push(c2);
                    }
                    // \* 标记的可忽略组：仅消费符号，由后续控制字触发整组跳过
                    Some('*') => {
                        chars.next();
                    }
                    // \ 后紧跟换行视为段落（部分写出器行为）
                    Some('\n' | '\r') => {
                        chars.next();
                        flush_ansi(&mut out, &mut ansi_bytes, encoding);
                        out.push('\n');
                    }
                    _ => {}
                }
            }
            c => {
                flush_ansi(&mut out, &mut ansi_bytes, encoding);
                out.push(c);
            }
        }
    }
    flush_ansi(&mut out, &mut ansi_bytes, encoding);
    out
}

/// 获取当前鼠标位置（屏幕坐标）
#[tauri::command]
pub async fn get_mouse_position() -> Result<(i32, i32), String> {
    #[cfg(target_os = "windows")]
    {
        unsafe {
            let mut point = POINT { x: 0, y: 0 };
            if GetCursorPos(&mut point).is_ok() {
                Ok((point.x, point.y))
            } else {
                Err("无法获取鼠标位置".to_string())
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        // 非 Windows 平台返回一个默认值或错误
        Err("当前平台不支持获取鼠标位置".to_string())
    }
}

// --- 数据持久化命令 ---

/// 保存剪贴板历史到文件
#[tauri::command]
pub async fn save_clipboard_history(
    state: State<'_, Arc<AppState>>,
) -> Result<(), String> {
    // 获取历史数据（在锁外获取，避免长时间持有锁）
    let history_data = {
        let history_lock = lock_or_recover(&state.history);
        history_lock.clone()
    };
    let history_len = history_data.len();
    let datastore = state.datastore.clone();

    // 将同步 I/O 操作放到 spawn_blocking 中执行
    tokio::task::spawn_blocking(move || {
        datastore.save_clipboard_history(&history_data)
            .map_err(|e| format!("Failed to save clipboard history: {}", e))?;
        Ok::<(), String>(())
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    info!("Clipboard history saved on demand ({} items)", history_len);
    Ok(())
}

/// 从文件加载剪贴板历史
#[tauri::command]
pub async fn load_clipboard_history_command(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<ClipboardItem>, String> {
    let datastore = state.datastore.clone();

    // 将同步 I/O 操作放到 spawn_blocking 中执行
    let loaded_history = tokio::task::spawn_blocking(move || {
        datastore.load_clipboard_history()
            .map_err(|e| format!("Failed to load clipboard history: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    let loaded_len = loaded_history.len();

    // 更新内存中的历史记录
    {
        let mut history_lock = lock_or_recover(&state.history);
        *history_lock = loaded_history.clone();
    }

    info!("Clipboard history loaded on demand ({} items)", loaded_len);
    Ok(loaded_history)
}

/// 保存设置到文件
#[tauri::command]
pub async fn save_settings(
    state: State<'_, Arc<AppState>>,
    settings: serde_json::Value,
) -> Result<(), String> {
    let datastore = state.datastore.clone();
    // 保存成功后同步刷新内存中的解密器配置，新密钥/开关立即生效
    let decryptor_settings = settings.clone();

    // 将同步 I/O 操作放到 spawn_blocking 中执行
    tokio::task::spawn_blocking(move || {
        datastore.save_settings(&settings)
            .map_err(|e| format!("Failed to save settings: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    crate::decryptors::apply_settings(&decryptor_settings);
    // 同步设置变更后立即生效：启停/换端口重启同步服务端，后台任务读取新配置
    crate::sync::apply_settings(&decryptor_settings, state.inner());

    info!("Settings saved successfully");
    Ok(())
}

/// 从文件加载设置
#[tauri::command]
pub async fn load_settings_command(
    state: State<'_, Arc<AppState>>,
) -> Result<serde_json::Value, String> {
    let datastore = state.datastore.clone();

    // 将同步 I/O 操作放到 spawn_blocking 中执行
    let settings = tokio::task::spawn_blocking(move || {
        datastore.load_settings()
            .map_err(|e| format!("Failed to load settings: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    info!("Settings loaded successfully");
    Ok(settings)
}

// --- 全局快捷键命令 ---

/// 把快捷键字符串里的 "Win" 修饰符改写成解析器认识的 "Super"。
///
/// global-hotkey 的解析器只认 COMMAND / CMD / SUPER 三种 SUPER 写法，
/// "Win+V" 会被当成主键去查 parse_key 而失败。前端录制器产出的是 "Win+X"，
/// 且设置文件里可能已经存有这类值（含启动时 lib.rs 直接读盘注册那条路径），
/// 因此统一在解析前归一化，而不是指望每个调用方各自记得转换。
fn normalize_shortcut_str(shortcut: &str) -> String {
    shortcut
        .split('+')
        .map(|token| {
            if token.trim().eq_ignore_ascii_case("win") {
                "Super".to_string()
            } else {
                token.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// 解析快捷键字符串（先归一化 Win 写法）。
///
/// 所有 Shortcut 解析都必须走这里，避免新增调用点时漏掉归一化。
fn parse_shortcut(shortcut: &str) -> Result<Shortcut, String> {
    normalize_shortcut_str(shortcut)
        .parse::<Shortcut>()
        .map_err(|e| format!("Failed to parse shortcut '{}': {:?}", shortcut, e))
}

/// 内部辅助：在 app_handle 上注册单个全局快捷键，写入 SHORTCUT_ACTION_MAP。
/// 由 `register_global_shortcut` 命令和应用启动时的 setup() 共用。
pub fn register_shortcut_internal(
    app_handle: &AppHandle,
    shortcut: &str,
    action: &str,
) -> Result<(), String> {
    use crate::common::globals::SHORTCUT_ACTION_MAP;
    use tauri::Emitter;

    info!("[shortcut] register_shortcut_internal: shortcut='{}', action='{}'", shortcut, action);

    // 解析快捷键字符串（parse_shortcut 内部已做 Win → Super 归一化）
    let shortcut_parsed = parse_shortcut(shortcut)?;

    // 获取全局快捷键管理器
    let global_shortcut = app_handle.global_shortcut();

    // 检查快捷键是否已注册，如果是则先注销
    if global_shortcut.is_registered(shortcut_parsed) {
        info!("[shortcut] 已注册，先注销: {}", shortcut);
        global_shortcut.unregister(shortcut_parsed)
            .map_err(|e| format!("Failed to unregister existing shortcut: {:?}", e))?;
    }

    // 获取 app_handle 的克隆用于回调
    let app_handle_for_callback = app_handle.clone();
    let action_for_callback = action.to_string();

    // 注册新的快捷键，设置回调触发事件
    global_shortcut.on_shortcut(shortcut_parsed, move |_app, _shortcut, _event| {
        info!("[shortcut] 触发回调: action={}", action_for_callback);
        // 发送事件给前端
        let _ = app_handle_for_callback.emit(&format!("shortcut-{}", action_for_callback), ());
    })
    .map_err(|e| format!("Failed to register shortcut with callback: {:?}", e))?;

    info!("[shortcut] 注册成功: shortcut='{}', action='{}'", shortcut, action);

    // 存储快捷键到动作的映射
    {
        let mut map = lock_or_recover(&SHORTCUT_ACTION_MAP);
        map.insert(shortcut.to_string(), action.to_string());
    }

    Ok(())
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    /// "Win+V" 必须能解析，且与 "Super+V" 解析成同一个热键。
    /// 这条断言是本次修复的回归护栏：解析器一旦不再接受 Win 写法，
    /// 前端录制出来的快捷键会静默注册失败。
    #[test]
    fn test_win_shortcut_parses_like_super() {
        let from_win = parse_shortcut("Win+V").expect("Win+V 应可解析");
        let from_super = parse_shortcut("Super+V").expect("Super+V 应可解析");
        assert_eq!(from_win, from_super);
    }

    #[test]
    fn test_normalize_keeps_other_tokens_untouched() {
        assert_eq!(normalize_shortcut_str("Ctrl+Shift+A"), "Ctrl+Shift+A");
        assert_eq!(normalize_shortcut_str("win+F5"), "Super+F5");
        // 主键原样保留，不能被误当修饰符改写
        assert_eq!(normalize_shortcut_str("Win+Win+A"), "Super+Super+A");
        assert_eq!(normalize_shortcut_str(""), "");
    }

    /// 非法的快捷键仍要报错，不能被归一化「洗白」
    #[test]
    fn test_invalid_shortcut_still_errors() {
        assert!(parse_shortcut("Win+").is_err());
        assert!(parse_shortcut("NotAKey").is_err());
    }
}

/// 注册全局快捷键
#[tauri::command]
pub async fn register_global_shortcut(
    app_handle: AppHandle,
    shortcut: String,
    action: String,
) -> Result<(), String> {
    register_shortcut_internal(&app_handle, &shortcut, &action)
}

/// 注销全局快捷键
#[tauri::command]
pub async fn unregister_global_shortcut(
    app_handle: AppHandle,
    shortcut: String,
) -> Result<(), String> {
    use crate::common::globals::SHORTCUT_ACTION_MAP;

    let shortcut_parsed = parse_shortcut(&shortcut)?;

    let global_shortcut = app_handle.global_shortcut();

    if global_shortcut.is_registered(shortcut_parsed) {
        global_shortcut.unregister(shortcut_parsed)
            .map_err(|e| format!("Failed to unregister shortcut: {:?}", e))?;

        // 从映射表中移除
        let mut map = lock_or_recover(&SHORTCUT_ACTION_MAP);
        map.remove(&shortcut);
    }

    Ok(())
}

// --- 文本扩展规则命令 ---

/// 加载文本扩展规则
#[tauri::command]
pub async fn load_text_expand_rules(
    state: State<'_, Arc<AppState>>,
) -> Result<Vec<crate::core::data_store::TextExpandRuleData>, String> {
    let datastore = state.datastore.clone();
    let rules = tokio::task::spawn_blocking(move || {
        datastore.load_text_expand_rules()
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;
    info!("Text expand rules loaded ({} rules)", rules.len());
    Ok(rules)
}

/// 保存文本扩展规则
#[tauri::command]
pub async fn save_text_expand_rules(
    state: State<'_, Arc<AppState>>,
    mut rules: Vec<crate::core::data_store::TextExpandRuleData>,
) -> Result<(), String> {
    let datastore = state.datastore.clone();
    let rules_count = rules.len();
    tokio::task::spawn_blocking(move || {
        // 与旧规则对比：删除的 key 记录删除标记，新增/修改的 key 刷新 updated_at 并清除旧标记
        let old_rules = datastore.load_text_expand_rules().unwrap_or_default();
        let now = crate::sync::now_ms() as i64;
        let new_keys: std::collections::HashSet<String> =
            rules.iter().map(|r| r.key.clone()).collect();

        let deleted_keys: Vec<String> = old_rules
            .iter()
            .filter(|old| !new_keys.contains(&old.key))
            .map(|old| old.key.clone())
            .collect();
        if !deleted_keys.is_empty() {
            datastore.record_text_expand_deleted(&deleted_keys)?;
        }

        for rule in rules.iter_mut() {
            let old = old_rules.iter().find(|r| r.key == rule.key);
            match old {
                Some(old)
                    if old.content == rule.content
                        && old.group == rule.group
                        && old.description == rule.description
                        && old.date == rule.date =>
                {
                    rule.updated_at = old.updated_at;
                }
                _ => {
                    rule.updated_at = now;
                    datastore.clear_text_expand_tombstone(&rule.key)?;
                }
            }
        }

        datastore.save_text_expand_rules(&rules)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;
    info!("Text expand rules saved ({} rules)", rules_count);
    Ok(())
}

/// 重新加载文本扩展规则
#[tauri::command]
pub async fn reload_text_expand_rules(
    app_handle: tauri::AppHandle,
    text_expander: State<'_, Arc<Mutex<crate::core::text_expand::TextExpander>>>,
) -> Result<(), String> {
    // 修复：原实现使用 .map_err(|e| e.to_string())? 会把 poisoned mutex 直接当失败返回。
    // 正确做法：Mutex 中毒时 guard 仍可使用（数据可能不一致但仍能读），应 unwrap_or_else 恢复。
    let expander = text_expander.lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    expander.reload_rules(&app_handle);
    info!("Text expand rules reloaded");
    Ok(())
}

// --- 图片相关命令 ---

use std::sync::OnceLock;
use std::collections::{HashMap, VecDeque};

// 图片缓存：relative_path -> base64 编码的图片数据
// 修复：原实现使用无界 HashMap，长时间使用后会导致内存无限增长直至 OOM。
// 改为 LRU 缓存：插入新条目时若超出容量上限则淘汰最久未访问的条目。
const IMAGE_CACHE_CAPACITY: usize = 64; // 最多缓存 64 张图片的 base64

struct ImageCacheInner {
    map: HashMap<String, String>,
    order: VecDeque<String>, // 访问顺序：尾部为最新
}

static IMAGE_CACHE: OnceLock<Mutex<ImageCacheInner>> = OnceLock::new();

fn get_image_cache() -> &'static Mutex<ImageCacheInner> {
    IMAGE_CACHE.get_or_init(|| {
        Mutex::new(ImageCacheInner {
            map: HashMap::with_capacity(IMAGE_CACHE_CAPACITY),
            order: VecDeque::with_capacity(IMAGE_CACHE_CAPACITY),
        })
    })
}

fn cache_get(key: &str) -> Option<String> {
    let mut guard = get_image_cache().lock().ok()?;
    if let Some(v) = guard.map.get(key) {
        // 命中：先克隆值，再释放不可变借用，最后做 LRU 提升
        let cloned = v.clone();
        if let Some(pos) = guard.order.iter().position(|k| k == key) {
            guard.order.remove(pos);
        }
        guard.order.push_back(key.to_string());
        Some(cloned)
    } else {
        None
    }
}

fn cache_put(key: String, value: String) {
    let Ok(mut guard) = get_image_cache().lock() else { return };

    // 已存在：更新值并提升到队尾
    if guard.map.contains_key(&key) {
        guard.map.insert(key.clone(), value);
        if let Some(pos) = guard.order.iter().position(|k| k == &key) {
            guard.order.remove(pos);
        }
        guard.order.push_back(key);
        return;
    }

    // 容量上限：淘汰最旧的条目（队首）
    while guard.map.len() >= IMAGE_CACHE_CAPACITY {
        if let Some(oldest) = guard.order.pop_front() {
            guard.map.remove(&oldest);
        } else {
            break;
        }
    }

    guard.map.insert(key.clone(), value);
    guard.order.push_back(key);
}

/// 主动失效某条缓存（删除图片时调用，避免返回过期数据）
#[allow(dead_code)]
fn cache_invalidate(key: &str) {
    if let Ok(mut guard) = get_image_cache().lock() {
        guard.map.remove(key);
        if let Some(pos) = guard.order.iter().position(|k| k == key) {
            guard.order.remove(pos);
        }
    }
}

/// 读取图片并返回 base64（供前端显示）
#[tauri::command]
pub async fn read_image_as_base64(
    state: State<'_, Arc<AppState>>,
    relative_path: String,
) -> Result<String, String> {
    // 先检查缓存（LRU）
    if let Some(cached) = cache_get(&relative_path) {
        return Ok(cached);
    }

    // 缓存未命中，从磁盘加载
    let datastore = state.datastore.clone();
    let relative_path_for_load = relative_path.clone();
    let image_data = tokio::task::spawn_blocking(move || {
        datastore.load_image(&relative_path_for_load)
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    // 转换为 base64
    let base64_str = STANDARD.encode(&image_data);

    // 加入 LRU 缓存（容量上限由 cache_put 内部保证）
    cache_put(relative_path, base64_str.clone());

    Ok(base64_str)
}

/// 获取图片绝对路径（供前端显示）
#[tauri::command]
pub async fn get_image_path(
    state: State<'_, Arc<AppState>>,
    relative_path: String,
) -> Result<String, String> {
    let datastore = state.datastore.clone();
    let absolute_path = tokio::task::spawn_blocking(move || {
        Ok::<_, String>(datastore.get_image_absolute_path(&relative_path))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;
    Ok(absolute_path.to_string_lossy().to_string())
}

// --- 自启动命令 ---

/// 设置开机自启动
#[tauri::command]
pub async fn set_autostart(
    app_handle: tauri::AppHandle,
    enable: bool,
) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;

    let autolaunch = app_handle.autolaunch();

    if enable {
        autolaunch.enable()
            .map_err(|e| format!("Failed to enable autostart: {:?}", e))?;
        info!("Autostart enabled");
    } else {
        autolaunch.disable()
            .map_err(|e| format!("Failed to disable autostart: {:?}", e))?;
        info!("Autostart disabled");
    }

    Ok(())
}

/// 获取开机自启动状态
#[tauri::command]
pub async fn get_autostart_status(
    app_handle: tauri::AppHandle,
) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;

    let autolaunch = app_handle.autolaunch();
    let is_enabled = autolaunch.is_enabled()
        .map_err(|e| format!("Failed to get autostart status: {:?}", e))?;

    Ok(is_enabled)
}

/// Windows 自启动注册位置（HKCU），与 auto-launch 内部使用的键一致
#[cfg(target_os = "windows")]
const AUTOSTART_REGKEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run";

/// 读取自启动注册项中记录的命令行（可执行文件路径 + 启动参数）。
///
/// 注册项由系统侧维护，只有直接读注册表才能发现程序移动/重装后残留的旧路径。
/// 非 Windows 平台暂无对应实现。
#[cfg(target_os = "windows")]
fn read_autostart_registered_command(app_name: &str) -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(AUTOSTART_REGKEY)
        .ok()?
        .get_value::<String, _>(app_name)
        .ok()
}

#[cfg(not(target_os = "windows"))]
fn read_autostart_registered_command(_app_name: &str) -> Option<String> {
    None
}

/// 当前可执行文件应注册的启动命令，与自启动插件写入注册项的内容保持一致
fn current_autostart_command() -> String {
    let exe = env::current_exe()
        .map(|path| path.display().to_string())
        .unwrap_or_default();

    if AUTOSTART_ARGS.is_empty() {
        exe
    } else {
        format!("{} {}", exe, AUTOSTART_ARGS.join(" "))
    }
}

/// 汇总自启动状态：是否启用、已注册路径、当前程序应注册的路径
fn autostart_info(app_handle: &tauri::AppHandle) -> Result<serde_json::Value, String> {
    use tauri_plugin_autostart::ManagerExt;

    let enabled = app_handle
        .autolaunch()
        .is_enabled()
        .map_err(|e| format!("Failed to get autostart status: {:?}", e))?;

    Ok(serde_json::json!({
        "enabled": enabled,
        "registered_path": read_autostart_registered_command(&app_handle.package_info().name),
        "current_path": current_autostart_command(),
    }))
}

/// 获取自启动状态（是否启用 + 已注册路径 + 当前程序应注册的路径）
#[tauri::command]
pub async fn get_autostart_info(
    app_handle: tauri::AppHandle,
) -> Result<serde_json::Value, String> {
    autostart_info(&app_handle)
}

/// 按当前可执行文件路径重新注册自启动。
///
/// 程序移动或重装后注册项可能仍指向旧路径，重新写入即可修正（enable 会覆盖同名注册项）。
#[tauri::command]
pub async fn refresh_autostart(
    app_handle: tauri::AppHandle,
) -> Result<serde_json::Value, String> {
    use tauri_plugin_autostart::ManagerExt;

    app_handle
        .autolaunch()
        .enable()
        .map_err(|e| format!("Failed to re-register autostart: {:?}", e))?;
    info!("Autostart re-registered with current path");

    autostart_info(&app_handle)
}

// --- MCP 服务命令 ---

/// 获取 MCP 服务状态
#[tauri::command]
pub fn get_mcp_status() -> Result<serde_json::Value, String> {
    use crate::common::globals::MCP_SERVER_HANDLE;

    let handle = MCP_SERVER_HANDLE.lock().map_err(|e| e.to_string())?;
    let is_running = handle.is_some();

    Ok(serde_json::json!({
        "is_running": is_running
    }))
}

/// 启动 MCP 服务
#[tauri::command]
pub async fn start_mcp_service(
    app_handle: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    port: u16,
) -> Result<String, String> {
    use crate::common::globals::MCP_SERVER_HANDLE;
    use crate::mcp::start_mcp_server;

    // 检查是否已经在运行
    {
        let handle = MCP_SERVER_HANDLE.lock().map_err(|e| e.to_string())?;
        if handle.is_some() {
            return Err("MCP 服务已经在运行".to_string());
        }
    }

    // 启动服务
    let history_arc = state.history.clone();
    let handle = start_mcp_server(port, Some(Arc::new(app_handle)), history_arc)?;

    // 保存句柄
    {
        let mut mcp_handle = MCP_SERVER_HANDLE.lock().map_err(|e| e.to_string())?;
        *mcp_handle = Some(handle);
    }

    info!("MCP service started on port {}", port);
    Ok(format!("MCP 服务已启动，端口: {}", port))
}

/// 停止 MCP 服务
#[tauri::command]
pub fn stop_mcp_service() -> Result<(), String> {
    use crate::common::globals::MCP_SERVER_HANDLE;

    let mut handle = MCP_SERVER_HANDLE.lock().map_err(|e| e.to_string())?;

    if let Some(h) = handle.take() {
        h.cancel_token.cancel();
        info!("MCP service stopped");
        Ok(())
    } else {
        Err("MCP 服务未在运行".to_string())
    }
}

/// 重启 MCP 服务（用于更改端口后重启）
#[tauri::command]
pub async fn restart_mcp_service(
    app_handle: tauri::AppHandle,
    state: State<'_, Arc<AppState>>,
    port: u16,
) -> Result<String, String> {
    // 先停止
    let _ = stop_mcp_service();

    // 等待一小段时间确保端口释放
    tokio::time::sleep(tokio::time::Duration::from_millis(500)).await;

    // 再启动
    start_mcp_service(app_handle, state, port).await
}

// --- 多端同步命令 ---

/// 获取多端同步状态（服务端是否运行、上次同步时间与结果）
#[tauri::command]
pub fn get_sync_status() -> Result<serde_json::Value, String> {
    Ok(crate::sync::status_json())
}

/// 立即执行一次多端同步
#[tauri::command]
pub async fn sync_now(state: State<'_, Arc<AppState>>) -> Result<serde_json::Value, String> {
    let summary = crate::sync::perform_sync(state.inner().clone()).await?;
    Ok(serde_json::json!({
        "history": summary.history,
        "favorites": summary.favorites,
        "text_expand": summary.text_expand,
    }))
}

/// 测试与远端同步服务端的连通性
#[tauri::command]
pub async fn test_sync_connection(
    host: String,
    port: u16,
    proxy: String,
) -> Result<serde_json::Value, String> {
    crate::sync::test_connection(&host, port, &proxy).await
}

/// 获取远端部署教程/提示词全文（设置页一键复制）
#[tauri::command]
pub fn get_sync_deploy_prompt() -> Result<String, String> {
    Ok(crate::sync::deploy_prompt())
}

// --- Markdown to Docx via Pandoc ---

/// 获取缓存目录路径（用户目录下的 .snipjet/cache）
fn get_cache_dir() -> Result<PathBuf, String> {
    let home_dir = dirs::home_dir()
        .ok_or("无法获取用户主目录")?;
    let cache_dir = home_dir.join(".snipjet").join("cache");

    // 确保目录存在
    fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("创建缓存目录失败: {}", e))?;

    Ok(cache_dir)
}

/// 使用 Pandoc 将 Markdown 转换为 Docx
/// 优先从环境变量 PANDOC_PATH 读取 pandoc 路径
/// 支持自定义参考模板（template_path）
async fn markdown_to_docx_with_pandoc(
    markdown_content: &str,
    template_path: Option<&str>,
) -> Result<PathBuf, String> {
    // 获取 pandoc 路径（从环境变量或系统 PATH）
    let pandoc_path = env::var("PANDOC_PATH")
        .unwrap_or_else(|_| {
            if cfg!(windows) {
                "pandoc.exe".to_string()
            } else {
                "pandoc".to_string()
            }
        });

    // 获取缓存目录
    let cache_dir = get_cache_dir()?;

    // 生成临时文件名（使用内容哈希）
    let content_hash = ClipboardManager::generate_hash(markdown_content.as_bytes());
    let docx_path = cache_dir.join(format!("{}.docx", content_hash));
    let md_path = cache_dir.join(format!("{}.md", content_hash));

    // 写入 markdown 文件
    fs::write(&md_path, markdown_content)
        .map_err(|e| format!("写入临时 markdown 文件失败: {}", e))?;

    // 验证模板文件（如果提供）
    if let Some(template) = template_path {
        if !template.is_empty() {
            let template_path = std::path::Path::new(template);
            if !template_path.exists() {
                return Err(format!("模板文件不存在: {}", template));
            }
            // 检查文件扩展名
            if let Some(ext) = template_path.extension() {
                let ext = ext.to_string_lossy().to_lowercase();
                if ext != "docx" {
                    warn!("模板文件可能不是有效的 docx 格式: {}", template);
                }
            }
        }
    }

    // 构建 pandoc 命令
    let mut cmd = Command::new(&pandoc_path);
    cmd.arg(&md_path)
        .arg("-o")
        .arg(&docx_path)
        .arg("-f")
        .arg("markdown")
        .arg("-t")
        .arg("docx")
        .arg("--wrap=none");

    // 如果提供了模板路径，添加 --reference-doc 参数
    if let Some(template) = template_path {
        if !template.is_empty() && std::path::Path::new(template).exists() {
            info!("使用 Pandoc 参考模板: {}", template);
            // 使用引用确保路径中的空格被正确处理
            cmd.arg("--reference-doc").arg(std::ffi::OsStr::new(template));
        } else {
            warn!("模板路径无效或不存在: {:?}", template);
        }
    }

    info!("执行 Pandoc 命令，参数: {:?}", cmd.get_args().collect::<Vec<_>>());

    let output = cmd.output()
        .map_err(|e| format!("执行 pandoc 失败: {}。请确保 pandoc 已安装，或设置 PANDOC_PATH 环境变量", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        error!("Pandoc 转换失败:\nstderr: {}\nstdout: {}", stderr, stdout);
        return Err(format!("Pandoc 转换失败: {}", stderr));
    }

    // 删除临时 markdown 文件
    let _ = fs::remove_file(&md_path);

    Ok(docx_path)
}

/// 读取文件内容为字节
fn read_file_to_bytes(path: &PathBuf) -> Result<Vec<u8>, String> {
    fs::read(path)
        .map_err(|e| format!("读取文件失败: {}", e))
}

/// 复制 Markdown 为 Docx 格式到剪贴板
/// 支持自定义参考模板
#[tauri::command]
pub async fn copy_markdown_as_docx(
    content: String,
    template_path: Option<String>,
) -> Result<String, String> {
    // 1. 生成 docx 文件（使用自定义模板）
    let docx_path = markdown_to_docx_with_pandoc(&content, template_path.as_deref()).await?;

    // 2. 计算 Hash 并更新全局 LAST_HASH
    let docx_bytes = read_file_to_bytes(&docx_path)?;
    let hash = ClipboardManager::generate_hash(&docx_bytes);
    {
        let mut last_hash_lock = lock_or_recover(&LAST_HASH);
        *last_hash_lock = hash.clone();
    }

    // 3. 将 docx 文件内容设置到剪贴板（使用 clipboard-rs 的文件设置功能）
    let ctx = ClipboardContext::new()
        .map_err(|e| format!("初始化剪贴板失败: {:?}", e))?;

    // 设置文件列表到剪贴板
    let file_path_str = docx_path.to_string_lossy().to_string();
    ctx.set_files(vec![file_path_str.clone()])
        .map_err(|e| format!("设置剪贴板文件失败: {:?}", e))?;

    // 设置剪贴板忽略时间
    set_clipboard_ignore_for(500);

    info!("Markdown 已转换为 Docx 并复制到剪贴板: {}", file_path_str);
    Ok(file_path_str)
}

/// 从历史清理设置中解析「按条数清理」的保留上限。
/// 未启用或阈值非法时返回 None（表示不限制）。
fn count_cleanup_limit(cleanup_obj: &serde_json::Value) -> Option<usize> {
    let enabled = cleanup_obj
        .get("count_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    if !enabled {
        return None;
    }
    cleanup_obj
        .get("count_threshold")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize)
        .filter(|v| *v > 0)
}

/// 更新历史清理设置（当前用于「按条数」上限），并立即对存量历史实时裁剪。
#[tauri::command]
pub fn update_history_cleanup(
    state: State<'_, Arc<AppState>>,
    cleanup: Option<serde_json::Value>,
) -> Result<(), String> {
    let limit = cleanup.as_ref().and_then(count_cleanup_limit);

    {
        let mut limit_lock = lock_or_recover(&state.history_count_limit);
        *limit_lock = limit;
    }
    info!("History count limit updated to: {:?}", limit);

    // 立即按新上限裁剪一次，使设置即时生效
    let Some(keep) = limit else {
        return Ok(());
    };

    match state.datastore.clean_history_by_count(keep) {
        Ok(deleted) if deleted > 0 => {
            let items = state.datastore.load_clipboard_history()?;
            let list_items: Vec<ClipboardItem> = items.iter().map(|it| it.to_list_item()).collect();
            {
                let mut history_lock = lock_or_recover(&state.history);
                *history_lock = items;
            }
            state.datastore.reset_last_saved_history();

            let payload = serde_json::json!({
                "type": "state-changed",
                "items": list_items
            });
            if let Err(e) = state.app_handle.emit("clipboard-update", &payload) {
                error!("Event emit error: {:?}", e);
            }
            info!(
                "History trimmed on cleanup update: deleted={}, keep={}",
                deleted, keep
            );
        }
        Ok(_) => {}
        Err(e) => error!("Failed to trim history on cleanup update: {}", e),
    }

    Ok(())
}

/// 更新预览字符上限，并按新上限刷新存量预览
#[tauri::command]
pub fn update_preview_max_chars(
    state: State<'_, Arc<AppState>>,
    max_chars: Option<usize>,
) -> Result<(), String> {
    let cap = max_chars
        .filter(|v| *v > 0)
        .unwrap_or(DEFAULT_PREVIEW_MAX_CHARS);
    PREVIEW_MAX_CHARS.store(cap, Ordering::Relaxed);
    info!("Preview max chars updated to: {}", cap);

    // 1. 按新上限重算数据库里的存量预览（历史表 + 收藏表）
    match state.datastore.refresh_previews() {
        Ok(count) => info!("Refreshed {} stored previews", count),
        Err(e) => error!("Failed to refresh stored previews: {}", e),
    }

    // 2. 重新载入内存数据，让列表推送使用新预览
    let items = state.datastore.load_clipboard_history()?;
    let list_items: Vec<ClipboardItem> = items.iter().map(|it| it.to_list_item()).collect();
    {
        let mut history_lock = lock_or_recover(&state.history);
        *history_lock = items;
    }
    if let Ok(favorites) = state.datastore.load_favorites() {
        let mut favorites_lock = lock_or_recover(&state.favorites);
        *favorites_lock = favorites;
    }

    // 3. 立即通知前端刷新列表
    let payload = serde_json::json!({
        "type": "state-changed",
        "items": list_items
    });
    if let Err(e) = state.app_handle.emit("clipboard-update", &payload) {
        error!("Event emit error: {:?}", e);
    }

    Ok(())
}

/// 按条数清理历史（仅删除非收藏项）
/// 返回实际删除的条目数。
#[tauri::command]
pub async fn clean_history_by_count(
    state: State<'_, Arc<AppState>>,
    keep_count: usize,
) -> Result<usize, String> {
    let datastore = state.datastore.clone();

    // 将同步 I/O 操作放到 spawn_blocking 中执行
    let deleted = tokio::task::spawn_blocking(move || {
        datastore
            .clean_history_by_count(keep_count)
            .map_err(|e| format!("Failed to clean history by count: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    // 同步清理内存历史（按 id 剔除已被删除的项），并刷新 last_saved 缓存
    if deleted > 0 {
        let datastore = state.datastore.clone();
        // 重新读取最新历史以保证内存与数据库一致
        let history = tokio::task::spawn_blocking(move || datastore.load_clipboard_history())
            .await
            .map_err(|e| format!("Task join error: {}", e))??;
        let mut history_lock = lock_or_recover(&state.history);
        *history_lock = history;
        state.datastore.reset_last_saved_history();
    }

    info!("Cleaned history by count: deleted={}, keep={}", deleted, keep_count);
    Ok(deleted)
}

/// 按时间清理历史（仅删除非收藏项）
/// `days`：删除 N 天前的条目
/// 返回实际删除的条目数。
#[tauri::command]
pub async fn clean_history_by_age(
    state: State<'_, Arc<AppState>>,
    days: i64,
) -> Result<usize, String> {
    if days <= 0 {
        return Err("days must be positive".to_string());
    }

    let datastore = state.datastore.clone();

    let deleted = tokio::task::spawn_blocking(move || {
        datastore
            .clean_history_by_age_days(days)
            .map_err(|e| format!("Failed to clean history by age: {}", e))
    })
    .await
    .map_err(|e| format!("Task join error: {}", e))??;

    if deleted > 0 {
        let datastore = state.datastore.clone();
        let history = tokio::task::spawn_blocking(move || datastore.load_clipboard_history())
            .await
            .map_err(|e| format!("Task join error: {}", e))??;
        let mut history_lock = lock_or_recover(&state.history);
        *history_lock = history;
        state.datastore.reset_last_saved_history();
    }

    info!(
        "Cleaned history by age: deleted={}, days={}",
        deleted, days
    );
    Ok(deleted)
}

/// 启动时根据设置执行一次历史清理。
/// 不返回任何值，仅在内部记录日志。
pub fn run_startup_history_cleanup(
    state: &Arc<AppState>,
    history_cleanup_settings: &serde_json::Value,
) {
    use serde_json::Value;

    // 安全读取：缺失或类型不匹配均视为不启用
    let cleanup_obj = match history_cleanup_settings {
        Value::Object(_) => history_cleanup_settings,
        _ => return,
    };

    // 1. 按条数清理：同时把上限写入共享状态，供新增条目时实时裁剪
    let count_limit = count_cleanup_limit(cleanup_obj);
    let count_enabled = count_limit.is_some();
    {
        let mut limit_lock = lock_or_recover(&state.history_count_limit);
        *limit_lock = count_limit;
        info!("启动：历史按条数上限设为 {:?}", count_limit);
    }

    if let Some(keep) = count_limit {
        info!("启动清理：按条数保留最新 {} 条历史", keep);
        match state.datastore.clean_history_by_count(keep) {
            Ok(n) if n > 0 => {
                info!("启动清理：按条数删除了 {} 条历史", n);
            }
            Ok(_) => {
                info!("启动清理：按条数无需删除");
            }
            Err(e) => {
                log::error!("启动清理（按条数）失败: {}", e);
            }
        }
    }

    // 2. 按时间清理
    let age_enabled = cleanup_obj
        .get("age_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let age_days = cleanup_obj
        .get("age_days")
        .and_then(|v| v.as_i64());

    if age_enabled {
        if let Some(days) = age_days {
            if days > 0 {
                info!("启动清理：删除 {} 天前的历史", days);
                match state.datastore.clean_history_by_age_days(days) {
                    Ok(n) if n > 0 => {
                        info!("启动清理：按时间删除了 {} 条历史", n);
                    }
                    Ok(_) => {
                        info!("启动清理：按时间无需删除");
                    }
                    Err(e) => {
                        log::error!("启动清理（按时间）失败: {}", e);
                    }
                }
            }
        }
    }

    // 同步内存历史到最新数据库状态
    if count_enabled || age_enabled {
        if let Ok(history) = state.datastore.load_clipboard_history() {
            let mut history_lock = lock_or_recover(&state.history);
            *history_lock = history;
        }
        state.datastore.reset_last_saved_history();
    }
}

/// 获取系统已安装的字体族列表
/// 优先使用 OS 原生 API（名称解码由系统完成，绝对正确），
/// 失败时回退到扫描字体目录并解析 name 表。
#[tauri::command]
pub fn list_system_fonts() -> Vec<String> {
    // 进程内缓存：设置窗口每次打开都会调用，避免重复枚举（PowerShell 约 0.5s）
    if let Ok(guard) = SYSTEM_FONTS_CACHE.lock() {
        if let Some(cached) = guard.as_ref() {
            return cached.clone();
        }
    }

    let mut fonts: Vec<String> = Vec::new();

    #[cfg(target_os = "windows")]
    {
        match enumerate_fonts_windows() {
            Some(list) => fonts = list,
            None => {
                warn!("PowerShell 字体枚举失败，回退到目录扫描");
                let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".to_string());
                collect_fonts_from_dir(
                    &std::path::PathBuf::from(&windir).join("Fonts"),
                    &mut fonts,
                );
                // 用户字体目录
                if let Some(local_appdata) = dirs::data_local_dir() {
                    collect_fonts_from_dir(
                        &local_appdata.join("Microsoft/Windows/Fonts"),
                        &mut fonts,
                    );
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let candidates = [
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            PathBuf::from("/System/Library/Fonts/Supplemental"),
        ];
        for dir in &candidates {
            collect_fonts_from_dir(dir, &mut fonts);
        }
        if let Some(home) = dirs::home_dir() {
            collect_fonts_from_dir(&home.join("Library/Fonts"), &mut fonts);
        }
    }

    #[cfg(target_os = "linux")]
    {
        match enumerate_fonts_fc_list() {
            Some(list) => fonts = list,
            None => {
                let candidates = [
                    PathBuf::from("/usr/share/fonts"),
                    PathBuf::from("/usr/local/share/fonts"),
                    PathBuf::from("/usr/share/X11/fonts"),
                ];
                for dir in &candidates {
                    collect_fonts_from_dir(dir, &mut fonts);
                }
                if let Some(home) = dirs::home_dir() {
                    collect_fonts_from_dir(&home.join(".fonts"), &mut fonts);
                    collect_fonts_from_dir(&home.join(".local/share/fonts"), &mut fonts);
                }
            }
        }
    }

    // 排序并去重
    fonts.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()));
    fonts.dedup();

    info!("枚举系统字体完成，共 {} 个", fonts.len());

    // 写入进程内缓存
    if let Ok(mut guard) = SYSTEM_FONTS_CACHE.lock() {
        *guard = Some(fonts.clone());
    }

    fonts
}

/// Windows：通过 PowerShell 调用 GDI InstalledFontCollection 枚举字体族。
/// 名称由系统解码（正确处理 UTF-16 / 本地化名），无需解析字体二进制。
#[cfg(target_os = "windows")]
fn enumerate_fonts_windows() -> Option<Vec<String>> {
    use std::os::windows::process::CommandExt;

    let script = "[Console]::OutputEncoding=[System.Text.Encoding]::UTF8; \
Add-Type -AssemblyName System.Drawing; \
(New-Object System.Drawing.Text.InstalledFontCollection).Families | ForEach-Object { $_.Name }";

    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let fonts: Vec<String> = text
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    if fonts.is_empty() {
        None
    } else {
        Some(fonts)
    }
}

/// Linux：通过 fontconfig 枚举字体族
#[cfg(target_os = "linux")]
fn enumerate_fonts_fc_list() -> Option<Vec<String>> {
    let out = std::process::Command::new("fc-list")
        .arg(":")
        .arg("family")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let fonts: Vec<String> = text
        .lines()
        .flat_map(|l| l.split(','))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if fonts.is_empty() {
        None
    } else {
        Some(fonts)
    }
}

fn collect_fonts_from_dir(dir: &std::path::Path, fonts: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_fonts_from_dir(&path, fonts);
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_lowercase();
        if ext_lower != "ttf" && ext_lower != "otf" && ext_lower != "ttc" {
            continue;
        }
        if let Some(family) = extract_font_family(&path) {
            if !fonts.contains(&family) {
                fonts.push(family);
            }
        }
    }
}

/// 从字体文件提取字体族名
/// 优先解析 TTF/OTF 的 name 表 (NameID=1)，无法解析时再使用文件名
fn extract_font_family(path: &std::path::Path) -> Option<String> {
    // 1) 尝试解析 name 表
    if let Ok(bytes) = std::fs::read(path) {
        if let Some(family) = parse_ttf_family_name(&bytes) {
            return Some(family);
        }
    }
    // 2) 回退：用文件名
    let stem = path.file_stem().and_then(|s| s.to_str())?;
    let family = stem.split('-').next().unwrap_or(stem).trim().to_string();
    if family.is_empty() {
        None
    } else {
        Some(family)
    }
}

/// 解析 TTF/OTF/TTC name 表，提取 NameID=1 (Font Family) 的字符串
/// 参考：https://docs.microsoft.com/typography/opentype/spec/name
fn parse_ttf_family_name(bytes: &[u8]) -> Option<String> {
    if bytes.len() < 12 {
        return None;
    }
    // TTC 容器：'ttcf' 魔数 + version(4) + numFonts(4) + FontOffset[]，
    // 第一个子字体的偏移表在 bytes[12..16] 指向的位置。
    let base: usize = if &bytes[0..4] == b"ttcf" {
        if bytes.len() < 16 {
            return None;
        }
        let first_font = u32::from_be_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
        if first_font + 12 > bytes.len() {
            return None;
        }
        first_font
    } else {
        0
    };
    // 偏移表 (12 字节)：sfntVersion(4) + numTables(2) + searchRange 等(6)
    let num_tables = u16::from_be_bytes([bytes[base + 4], bytes[base + 5]]) as usize;
    if num_tables == 0 || num_tables > 512 {
        return None;
    }
    // 查找 'name' 表（表目录中的 offset 为相对文件开头的绝对偏移）
    let mut name_offset: Option<usize> = None;
    for i in 0..num_tables {
        let rec = base + 12 + i * 16;
        if rec + 16 > bytes.len() {
            return None;
        }
        let tag = &bytes[rec..rec + 4];
        if tag == b"name" {
            // tableRecord: tag(4), checkSum(4), offset(4), length(4)
            name_offset = Some(u32::from_be_bytes([
                bytes[rec + 8],
                bytes[rec + 9],
                bytes[rec + 10],
                bytes[rec + 11],
            ]) as usize);
            break;
        }
    }
    let name_off = name_offset?;
    if name_off + 6 > bytes.len() {
        return None;
    }

    // name 表头：format(2), count(2), stringOffset(2)
    let _format = u16::from_be_bytes([bytes[name_off], bytes[name_off + 1]]);
    let count = u16::from_be_bytes([bytes[name_off + 2], bytes[name_off + 3]]) as usize;
    let string_offset =
        u16::from_be_bytes([bytes[name_off + 4], bytes[name_off + 5]]) as usize;
    let storage_off = name_off + string_offset;

    // 收集候选字符串，元素为 (优先级, 文本)
    // 优先级：Windows+UTF16BE/GBK/Big5(本地语言) < Windows+UTF16BE(英文) < Windows+UCS-4 < Unicode < Macintosh
    let mut candidates: Vec<(u8, String)> = Vec::new();

    for i in 0..count {
        let rec = name_off + 6 + i * 12;
        if rec + 12 > bytes.len() {
            return None;
        }
        let platform_id = bytes[rec];
        let encoding_id = bytes[rec + 1];
        let language_id = u16::from_be_bytes([bytes[rec + 4], bytes[rec + 5]]);
        let name_id = u16::from_be_bytes([bytes[rec + 6], bytes[rec + 7]]);
        let length = u16::from_be_bytes([bytes[rec + 8], bytes[rec + 9]]) as usize;
        let str_off = u16::from_be_bytes([bytes[rec + 10], bytes[rec + 11]]) as usize;

        if name_id != 1 {
            continue;
        }
        // 只取 Windows / Unicode / Mac 平台的字符串
        if platform_id != 0 && platform_id != 1 && platform_id != 3 {
            continue;
        }

        let abs_off = storage_off + str_off;
        if abs_off + length > bytes.len() {
            continue;
        }
        let raw = &bytes[abs_off..abs_off + length];

        let decoded = decode_name_string(platform_id, encoding_id, raw);
        if let Some(text) = decoded {
            let trimmed = text.trim().to_string();
            if !trimmed.is_empty() && looks_like_font_name(&trimmed) {
                candidates.push((priority(platform_id, encoding_id, language_id), trimmed));
            }
        }
    }

    if candidates.is_empty() {
        return None;
    }
    candidates.sort_by_key(|(p, _)| *p);
    let best = candidates.into_iter().next()?.1;
    Some(best)
}

/// 粗略判断字符串是否像正常的字体族名
/// - 不可有 U+FFFD 替换字符
/// - 排除掉纯控制字符 / 反向字节序造成的高位垃圾
fn looks_like_font_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 64 {
        return false;
    }
    if s.contains('\u{FFFD}') {
        return false;
    }
    // 不允许超过 50% 的字符是 CJK 统一表意文字扩展之外的奇怪控制字符
    let bad = s
        .chars()
        .filter(|c| {
            let cp = *c as u32;
            cp < 0x20 && cp != 0x09 && cp != 0x0A
        })
        .count();
    bad == 0
}

/// 计算优先级：数值越小越优先
fn priority(platform_id: u8, encoding_id: u8, language_id: u16) -> u8 {
    match (platform_id, encoding_id) {
        (3, 1) => {
            // 中文系统首选中文条目
            if language_id == 0x0804 {
                0
            } else if language_id == 0x0404 {
                1
            } else if language_id == 0x0409 {
                2
            } else if language_id == 0 {
                3
            } else {
                4
            }
        }
        (3, 3) => {
            // GBK 编码的本地化条目
            if language_id == 0x0804 {
                5
            } else {
                6
            }
        }
        (3, 4) => 7, // Big5
        (3, 2) => 8, // ShiftJIS
        (3, 10) => 9,
        (3, _) => 10,
        (0, _) => 11,
        (1, _) => 12,
        _ => 99,
    }
}

/// 解码 name 表字符串
/// platformID=3 encodingID=0: Symbol (按字节单字节)
/// platformID=3 encodingID=1: Unicode BMP (UTF-16BE)
/// platformID=3 encodingID=2: ShiftJIS (Japanese)
/// platformID=3 encodingID=3: PRC (GB2312/GBK)
/// platformID=3 encodingID=4: Big5 (Traditional Chinese)
/// platformID=3 encodingID=5: Wansung (Korean)
/// platformID=3 encodingID=6: Johab
/// platformID=3 encodingID=10: UCS-4 (UTF-16BE 兼容，按双字节处理)
/// platformID=0: Unicode (UTF-16BE)
/// platformID=1 encodingID=0: MacRoman
fn decode_name_string(platform_id: u8, encoding_id: u8, raw: &[u8]) -> Option<String> {
    use encoding_rs::{UTF_16BE, UTF_16LE, MACINTOSH, SHIFT_JIS, GBK, BIG5, EUC_KR};

    match (platform_id, encoding_id) {
        (3, 0) => {
            let s: String = raw.iter().map(|b| *b as char).collect();
            Some(s)
        }
        (3, 1) | (3, 10) | (0, _) => {
            // 按 OTF 规范应使用 UTF-16BE，但实际数据可能是：
            // 1) 规范 BE（绝大多数字体）—— BE 解码直接正确
            // 2) LE 存储（部分工具）—— BE 解码会产生"ASCII<<8"错位字符
            // 先按 BE 解码，仅当出现字节交换签名时才尝试 LE 择优，
            // 避免把正常的日文/韩文/中文误切到 LE。
            let be = UTF_16BE.decode(raw).0.into_owned();
            if has_swap_signature(&be) {
                let le = UTF_16LE.decode(raw).0.into_owned();
                if text_quality(&le) > text_quality(&be) {
                    return Some(le);
                }
            }
            Some(be)
        }
        (3, 2) => Some(SHIFT_JIS.decode(raw).0.into_owned()),
        (3, 3) => Some(GBK.decode(raw).0.into_owned()),
        (3, 4) => Some(BIG5.decode(raw).0.into_owned()),
        (3, 5) => Some(EUC_KR.decode(raw).0.into_owned()),
        (1, 0) => Some(MACINTOSH.decode(raw).0.into_owned()),
        _ => None,
    }
}

/// 检查字符串是否带有字节序错位的典型签名：
/// - "ASCII<<8"字符（0x2000~0x9FFF 且低字节为 0，如 'E'=0x45 → U+4500）
/// - CJK 扩展 B/C/D/E/F/G 兼容区字符
/// - 替换字符 / C1 控制字符
/// 真实文字（中/日/韩/拉丁）几乎不会达到 ≥25% 的占比。
fn has_swap_signature(s: &str) -> bool {
    let total = s.chars().count();
    if total == 0 {
        return false;
    }
    let mut suspicious = 0usize;
    for c in s.chars() {
        let cp = c as u32;
        if (0x2000..=0x9FFF).contains(&cp) && (cp & 0xFF) == 0 {
            suspicious += 1;
        } else if (0x20000..=0x323AF).contains(&cp) || (0x2F800..=0x2FA1F).contains(&cp) {
            suspicious += 1;
        } else if cp == 0xFFFD || (0x80..=0x9F).contains(&cp) {
            suspicious += 1;
        }
    }
    suspicious * 4 >= total
}

/// 估算字符串的可读性分：越高越像正常文字
fn text_quality(s: &str) -> i32 {
    if s.is_empty() {
        return -1000;
    }
    let mut score: i32 = 0;
    for c in s.chars() {
        let cp = c as u32;
        if cp == 0xFFFD {
            score -= 50;
        } else if cp < 0x20 && cp != 0x09 && cp != 0x0A {
            score -= 20;
        } else if (0x2000..=0x7E00).contains(&cp) && (cp & 0xFF) == 0 {
            // 字节错位签名：ASCII 字符(0x20~0x7E)被字节交换后
            // 会落在 0x2000~0x7E00 且低字节恒为 0（如 'E'=0x45 → U+4500）。
            // 真实中文/韩文/假名的低字节几乎不会是 0。
            score -= 30;
        } else if (0x20..=0x7E).contains(&cp) {
            // ASCII 可打印：加分
            score += 4;
        } else if (0x4E00..=0x9FFF).contains(&cp)
            || (0x3400..=0x4DBF).contains(&cp)
            || (0xF900..=0xFAFF).contains(&cp)
        {
            // CJK 统一表意文字：加分
            score += 5;
        } else if (0x3040..=0x30FF).contains(&cp) {
            // 日文假名
            score += 3;
        } else if (0xAC00..=0xD7AF).contains(&cp) {
            // 韩文
            score += 3;
        } else if (0x20000..=0x2A6DF).contains(&cp)
            || (0x2A700..=0x2EBEF).contains(&cp)
            || (0x30000..=0x323AF).contains(&cp)
            || (0x2F800..=0x2FA1F).contains(&cp)
        {
            // CJK 扩展 B/C/D/E/F、G 及兼容扩展 —— 这些几乎都是字节错位产生的字符
            score -= 30;
        } else if cp > 0x10000 {
            score -= 5;
        } else if (0x80..=0x9F).contains(&cp) {
            score -= 10;
        } else if (0xA0..=0xFF).contains(&cp) {
            // Latin-1 补充区：常见重音字母
            score += 1;
        }
    }
    score
}

// --- 软件更新（手动检查 / 下载 / 安装）---
// 更新源由用户在设置里填写，支持 GitHub / Gitee 两种源，仓库 owner/name 一致。
// 版本号优先从 tag 解析，解析不到再回退到 release 名称、附件文件名。

/// Release 中可下载的单个附件（GitHub / Gitee 字段格式一致）
#[derive(serde::Serialize)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    /// 期望的 SHA-256（小写十六进制）：由同 release 下的校验和文件解析得到，
    /// 解析不到时为 None，此时下载不校验（兼容历史 release）。新增字段对前端是向后兼容的。
    pub expected_sha256: Option<String>,
}

/// 命中更新时返回的 release 信息
#[derive(serde::Serialize)]
pub struct UpdateRelease {
    pub version: String,
    pub tag_name: String,
    pub name: String,
    pub body: String,
    pub html_url: String,
    pub published_at: String,
    pub prerelease: bool,
    pub assets: Vec<UpdateAsset>,
}

/// 更新检查结果
#[derive(serde::Serialize)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub has_update: bool,
    pub release: Option<UpdateRelease>,
}

/// 支持的更新源类型
#[derive(Clone, Copy)]
enum UpdateSource {
    Github,
    Gitee,
}

impl UpdateSource {
    fn label(&self) -> &'static str {
        match self {
            UpdateSource::Github => "GitHub",
            UpdateSource::Gitee => "Gitee",
        }
    }

    /// 根据显式传入的 source 或仓库链接域名判定源类型；
    /// 未识别到匹配值时默认按 GitHub 处理（保留旧行为）。
    fn resolve(source_hint: Option<&str>, repo: &str) -> Self {
        match source_hint.map(|s| s.trim().to_ascii_lowercase()) {
            Some(s) if s == "gitee" => return UpdateSource::Gitee,
            Some(s) if s == "github" => return UpdateSource::Github,
            _ => {}
        }
        // 兜底：从仓库链接域名猜测
        if repo.to_ascii_lowercase().contains("gitee.com") {
            UpdateSource::Gitee
        } else {
            UpdateSource::Github
        }
    }
}

/// 从仓库链接解析出 (源, owner, repo)。
/// 支持 https://{github.com|gitee.com}/owner/repo、git@...:owner/repo、owner/repo。
fn parse_update_source(
    source_hint: Option<&str>,
    repo: &str,
) -> Result<(UpdateSource, String, String), String> {
    let trimmed = repo.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err("请先填写更新源仓库链接".to_string());
    }

    // 先按域名识别归属；链接不含域名时按 source_hint 判定
    let lower = trimmed.to_ascii_lowercase();
    let host: &str = if lower.contains("gitee.com") {
        "gitee.com"
    } else if lower.contains("github.com") {
        "github.com"
    } else {
        ""
    };

    let source = if !host.is_empty() {
        if host == "gitee.com" {
            UpdateSource::Gitee
        } else {
            UpdateSource::Github
        }
    } else {
        UpdateSource::resolve(source_hint, trimmed)
    };

    let without_git = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let path = if let Some(rest) = without_git.strip_prefix("git@github.com:") {
        rest.to_string()
    } else if let Some(rest) = without_git.strip_prefix("git@gitee.com:") {
        rest.to_string()
    } else if !host.is_empty() {
        // 大小写不敏感：用 lower 找位置，再在原字符串里切片
        let idx = lower.find(host).unwrap();
        without_git[idx + host.len()..]
            .trim_start_matches(['/', ':'])
            .to_string()
    } else {
        without_git.to_string()
    };

    let parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() != 2 {
        return Err(
            "更新源链接无法识别，请填写形如 https://github.com/owner/repo 或 https://gitee.com/owner/repo 的链接".to_string(),
        );
    }
    Ok((source, parts[0].to_string(), parts[1].to_string()))
}

/// 提取形如 x.y.z 的版本号
fn extract_version(text: &str) -> Option<(u64, u64, u64)> {
    use std::sync::OnceLock;

    static VERSION_RE: OnceLock<regex::Regex> = OnceLock::new();
    let re = VERSION_RE.get_or_init(|| {
        regex::Regex::new(r"(\d+)\.(\d+)\.(\d+)").expect("version regex should be valid")
    });

    let caps = re.captures(text)?;
    let major = caps.get(1)?.as_str().parse().ok()?;
    let minor = caps.get(2)?.as_str().parse().ok()?;
    let patch = caps.get(3)?.as_str().parse().ok()?;
    Some((major, minor, patch))
}

/// 依次从 tag、release 名称、附件文件名中解析版本号
fn release_version(release: &serde_json::Value) -> Option<(u64, u64, u64)> {
    if let Some(tag) = release.get("tag_name").and_then(|v| v.as_str()) {
        if let Some(version) = extract_version(tag) {
            return Some(version);
        }
    }
    if let Some(name) = release.get("name").and_then(|v| v.as_str()) {
        if let Some(version) = extract_version(name) {
            return Some(version);
        }
    }
    release
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|assets| {
            assets
                .iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                .find_map(extract_version)
        })
}

/// 读取 JSON 对象中的字符串字段（缺失时返回空串）
fn json_str(value: &serde_json::Value, key: &str) -> String {
    value
        .get(key)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 校验和清单的常见文件名（大小写不敏感）
const CHECKSUM_MANIFEST_NAMES: [&str; 2] = ["checksums.txt", "sha256sums.txt"];

/// 是否为校验和相关文件（清单或 `.sha256` 伴随文件）——这类附件本身不参与校验
fn is_checksum_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    CHECKSUM_MANIFEST_NAMES.contains(&lower.as_str()) || lower.ends_with(".sha256")
}

/// 判断字符串是否为 64 位十六进制摘要
fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// 解析 `sha256sum` 风格清单：每行 `<hex>  <文件名>`。
/// 兼容二进制模式的 `*文件名`、前导 `./` 以及反斜杠分隔的路径。
fn parse_checksum_manifest(text: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // 标准格式是 `<hex>  <name>`（两个空格），按空白切分即可
        let mut parts = line.split_whitespace();
        let Some(digest) = parts.next().filter(|d| is_sha256_hex(d)) else {
            continue;
        };
        let Some(name_part) = parts.next() else { continue };
        // 只保留文件名本身，清单里写成相对路径也能匹配
        let name = name_part
            .trim()
            .trim_start_matches('*')
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .trim_start_matches("./")
            .trim();
        if name.is_empty() {
            continue;
        }
        map.insert(name.to_ascii_lowercase(), digest.to_ascii_lowercase());
    }
    map
}

/// 从 `<asset>.sha256` 伴随文件内容里取摘要：
/// 既支持整份文件只有一行裸 hex，也支持标准 `<hex>  <文件名>` 格式
fn parse_companion_checksum(text: &str, asset_name: &str) -> Option<String> {
    if let Some(sum) = parse_checksum_manifest(text).remove(&asset_name.to_ascii_lowercase()) {
        return Some(sum);
    }
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?;
    let digest = first.split_whitespace().next()?;
    is_sha256_hex(digest).then(|| digest.to_ascii_lowercase())
}

/// 拉取附件文本内容（校验和文件都很小），失败一律返回 None，不影响更新检查本身
async fn fetch_asset_text(client: &reqwest::Client, url: &str) -> Option<String> {
    if url.trim().is_empty() {
        return None;
    }
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        warn!("下载校验和文件失败: {} (HTTP {})", url, resp.status());
        return None;
    }
    resp.text().await.ok()
}

/// 查找并解析 release 内的校验和清单（checksums.txt / sha256sums.txt），
/// 返回「文件名（小写） → sha256」表；不存在或内容为空时返回 None
async fn load_checksum_manifest(
    client: &reqwest::Client,
    assets: &[serde_json::Value],
) -> Option<std::collections::HashMap<String, String>> {
    let manifest = assets.iter().find(|a| {
        let name = json_str(a, "name").to_ascii_lowercase();
        CHECKSUM_MANIFEST_NAMES.contains(&name.as_str())
    })?;
    let url = json_str(manifest, "browser_download_url");
    let text = fetch_asset_text(client, &url).await?;
    let map = parse_checksum_manifest(&text);
    if map.is_empty() {
        warn!("校验和清单解析后为空: {}", url);
        return None;
    }
    info!("Loaded {} checksum entries from {}", map.len(), url);
    Some(map)
}

/// 解析单个附件的期望 SHA-256：优先取清单文件，清单里没有再回退到 `<文件名>.sha256` 伴随文件。
/// 两者都没有时返回 None —— 该附件按「不校验」处理（历史 release 兼容）。
async fn resolve_expected_sha256(
    client: &reqwest::Client,
    assets: &[serde_json::Value],
    manifest: &Option<std::collections::HashMap<String, String>>,
    asset_name: &str,
) -> Option<String> {
    if is_checksum_file(asset_name) {
        return None;
    }
    if let Some(sum) = manifest
        .as_ref()
        .and_then(|m| m.get(&asset_name.to_ascii_lowercase()))
    {
        return Some(sum.clone());
    }
    // 回退：同 release 下的 `<文件名>.sha256` 伴随文件
    let companion_name = format!("{}.sha256", asset_name);
    let companion = assets
        .iter()
        .find(|a| json_str(a, "name").eq_ignore_ascii_case(&companion_name))?;
    let companion_url = json_str(companion, "browser_download_url");
    let text = fetch_asset_text(client, &companion_url).await?;
    let sum = parse_companion_checksum(&text, asset_name);
    if sum.is_none() {
        warn!("解析伴随校验文件失败，内容不可用: {}", companion_name);
    }
    sum
}

/// 检查更新：拉取对应源的 releases，返回版本号最高且高于当前版本的那个
/// （含 pre-release；GitHub 忽略 draft，Gitee 没有 draft 概念）。
#[tauri::command]
pub async fn check_for_update(
    app_handle: AppHandle,
    source: Option<String>,
    repo: String,
) -> Result<UpdateCheckResult, String> {
    let (source_kind, owner, name) = parse_update_source(source.as_deref(), &repo)?;

    let api_url = match source_kind {
        UpdateSource::Github => format!(
            "https://api.github.com/repos/{}/{}/releases?per_page=100",
            owner, name
        ),
        UpdateSource::Gitee => format!(
            "https://gitee.com/api/v5/repos/{}/{}/releases?per_page=100",
            owner, name
        ),
    };

    let accept = match source_kind {
        UpdateSource::Github => "application/vnd.github+json",
        UpdateSource::Gitee => "application/json",
    };

    let client = reqwest::Client::builder()
        .user_agent("SnipJet-Updater")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| format!("初始化网络请求失败: {}", e))?;

    let resp = client
        .get(&api_url)
        .header("Accept", accept)
        .send()
        .await
        .map_err(|e| format!("连接 {} 失败: {}", source_kind.label(), e))?;

    let status = resp.status();
    if !status.is_success() {
        let label = source_kind.label();
        let msg = match status.as_u16() {
            404 => "找不到该仓库，请检查链接是否正确（需为公开仓库）".to_string(),
            403 | 429 => format!("{} 接口访问受限（可能触发了速率限制），请稍后再试", label),
            _ => format!("{} 接口返回错误: {}", label, status),
        };
        return Err(msg);
    }

    let releases: Vec<serde_json::Value> = resp
        .json()
        .await
        .map_err(|e| format!("解析 releases 数据失败: {}", e))?;

    let current_version = app_handle.package_info().version.to_string();
    let current = extract_version(&current_version);

    // 在所有非草稿 release 里挑版本号最高、且高于当前版本的一个
    let mut best: Option<((u64, u64, u64), &serde_json::Value)> = None;
    for release in &releases {
        // Gitee 无 draft 字段，此处通常就是 false
        if release.get("draft").and_then(|v| v.as_bool()).unwrap_or(false) {
            continue;
        }
        let Some(version) = release_version(release) else {
            continue;
        };
        if let Some(cur) = current {
            if version <= cur {
                continue;
            }
        }
        if best.as_ref().map(|(b, _)| version > *b).unwrap_or(true) {
            best = Some((version, release));
        }
    }

    // Gitee 的发布时间字段是 created_at，GitHub 是 published_at
    let published_field = match source_kind {
        UpdateSource::Github => "published_at",
        UpdateSource::Gitee => "created_at",
    };

    // 附件列表单独抽出：既用于拼装返回结果，也用于在同 release 里找校验和文件
    let asset_values: Vec<serde_json::Value> = best
        .as_ref()
        .and_then(|(_, rel)| rel.get("assets"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    // 清单只拉一次；没有清单时退化为逐个附件找 `.sha256` 伴随文件
    let checksum_manifest = load_checksum_manifest(&client, &asset_values).await;

    // 附件逐个解析校验和：解析需要发网络请求，必须放在 async 上下文里，
    // 所以这里用 match 而不是 Option::map
    let release = match best {
        Some((version, release)) => {
            let mut assets = Vec::with_capacity(asset_values.len());
            for asset in &asset_values {
                let name = json_str(asset, "name");
                // 两个源都用 browser_download_url
                let url = json_str(asset, "browser_download_url");
                let size = asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                let expected_sha256 =
                    resolve_expected_sha256(&client, &asset_values, &checksum_manifest, &name).await;
                if expected_sha256.is_none() {
                    warn!("附件未附带校验和，下载时将跳过完整性校验: {}", name);
                }
                assets.push(UpdateAsset {
                    name,
                    url,
                    size,
                    expected_sha256,
                });
            }

            Some(UpdateRelease {
                version: format!("{}.{}.{}", version.0, version.1, version.2),
                tag_name: json_str(release, "tag_name"),
                name: json_str(release, "name"),
                body: json_str(release, "body"),
                html_url: json_str(release, "html_url"),
                published_at: json_str(release, published_field),
                prerelease: release
                    .get("prerelease")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                assets,
            })
        }
        None => None,
    };

    info!(
        "Update check: source={} repo={}/{} current={} has_update={}",
        source_kind.label().to_ascii_lowercase(),
        owner,
        name,
        current_version,
        release.is_some()
    );

    Ok(UpdateCheckResult {
        current_version,
        has_update: release.is_some(),
        release,
    })
}

/// 判断当前是安装版还是便携版：Windows 卸载注册表项存在即视为安装版
#[tauri::command]
pub fn detect_install_type() -> String {
    if is_installed_on_windows() {
        "installer".to_string()
    } else {
        "portable".to_string()
    }
}

/// 在注册表卸载项里查找本应用（HKCU / HKLM，含 32 位视图）
#[cfg(target_os = "windows")]
fn is_installed_on_windows() -> bool {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
    const WOW_UNINSTALL: &str =
        r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";
    // 与打包配置一致：productName / bundle identifier
    const PRODUCT_KEYS: [&str; 2] = ["SnipJet", "com.snipjet.desktop"];

    let roots = [
        RegKey::predef(HKEY_CURRENT_USER),
        RegKey::predef(HKEY_LOCAL_MACHINE),
    ];

    for root in roots.iter() {
        for sub in [UNINSTALL, WOW_UNINSTALL] {
            let Ok(uninstall_root) = root.open_subkey(sub) else {
                continue;
            };
            for entry_name in uninstall_root.enum_keys().flatten() {
                if PRODUCT_KEYS
                    .iter()
                    .any(|key| entry_name.eq_ignore_ascii_case(key))
                {
                    return true;
                }
                let Ok(entry) = uninstall_root.open_subkey(&entry_name) else {
                    continue;
                };
                if let Ok(display_name) = entry.get_value::<String, _>("DisplayName") {
                    if display_name.to_lowercase().contains("snipjet") {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// 非 Windows 平台暂无卸载注册项可查，一律按便携版处理
#[cfg(not(target_os = "windows"))]
fn is_installed_on_windows() -> bool {
    false
}

/// 更新包的默认保存目录：系统「下载」文件夹（取不到时回退用户主目录）
#[tauri::command]
pub fn get_default_update_dir() -> String {
    dirs::download_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Downloads")))
        .unwrap_or_else(env::temp_dir)
        .to_string_lossy()
        .to_string()
}

/// 从下载地址中取出文件名（去掉查询串）
fn file_name_from_url(url: &str) -> String {
    let last = url
        .split('/')
        .last()
        .filter(|s| !s.is_empty())
        .unwrap_or("SnipJet-update.exe");
    last.split('?').next().unwrap_or(last).to_string()
}

/// 下载更新包到指定目录（为空则落到系统临时目录），返回完整路径。
/// 下载过程中通过 `update-download-progress` 事件推送进度。
/// `expected_sha256` 为该附件的期望摘要（来自 release 校验和文件，大小写不敏感）：
/// 给了就边下边算、下载完成后比对，不一致直接删文件报错；没给则只告警不拦截。
#[tauri::command]
pub async fn download_update(
    app_handle: AppHandle,
    url: String,
    dest_dir: Option<String>,
    expected_sha256: Option<String>,
) -> Result<String, String> {
    if url.trim().is_empty() {
        return Err("下载地址为空".to_string());
    }

    let dir = match dest_dir {
        Some(dir) if !dir.trim().is_empty() => PathBuf::from(dir.trim()),
        _ => env::temp_dir(),
    };
    fs::create_dir_all(&dir).map_err(|e| format!("创建下载目录失败: {}", e))?;
    let dest = dir.join(file_name_from_url(&url));

    let client = reqwest::Client::builder()
        .user_agent("SnipJet-Updater")
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| format!("初始化网络请求失败: {}", e))?;

    let mut resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("下载失败: {}", e))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(format!("下载失败: HTTP {}", status));
    }

    let total = resp.content_length().unwrap_or(0);
    let dest_display = dest.to_string_lossy().to_string();

    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();

    let mut file = tokio::fs::File::create(&dest)
        .await
        .map_err(|e| format!("创建文件失败: {}", e))?;

    let mut downloaded: u64 = 0;
    let mut last_emitted: u64 = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("读取下载数据失败: {}", e))?
    {
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|e| format!("写入文件失败: {}", e))?;
        downloaded += chunk.len() as u64;

        // 每 256 KB 推送一次进度，避免事件过于频繁
        if downloaded - last_emitted >= 256 * 1024 {
            last_emitted = downloaded;
            let _ = app_handle.emit(
                "update-download-progress",
                serde_json::json!({ "downloaded": downloaded, "total": total }),
            );
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|e| format!("写入文件失败: {}", e))?;
    drop(file);

    // 完整性校验：期望值来自 release 的校验和文件，取不到就只告警（兼容旧 release）
    let expected = expected_sha256
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());

    if let Some(expected) = expected {
        let actual = hex::encode(hasher.finalize());
        if actual != expected {
            // 校验不通过：立刻删掉，绝不把未经验证的安装包留在磁盘上给用户运行
            match fs::remove_file(&dest) {
                Ok(()) => error!("安装包 SHA-256 校验失败，已删除文件: {}", dest_display),
                Err(e) => error!(
                    "安装包 SHA-256 校验失败且删除文件失败（{}）: {}",
                    dest_display, e
                ),
            }
            return Err(format!(
                "安装包完整性校验失败，文件可能已损坏或被篡改，请重新下载。\n期望 SHA-256: {}\n实际 SHA-256: {}",
                expected, actual
            ));
        }
        info!("Update package verified (sha256) {}", dest_display);
    } else {
        warn!("未提供期望的 SHA-256，跳过完整性校验: {}", dest_display);
    }

    // 完成事件在校验通过后再发，避免前端把未通过校验的文件当成可用
    let _ = app_handle.emit(
        "update-download-progress",
        serde_json::json!({
            "downloaded": downloaded,
            "total": if total == 0 { downloaded } else { total },
        }),
    );

    info!("Update package downloaded to {}", dest_display);
    Ok(dest_display)
}

/// 静默安装更新包并重启应用。
/// 安装包会替换正在运行的程序文件，因此先启动一个后台脚本接管：
/// 等当前进程退出 → `/S` 静默安装 → 重新启动新版本，然后本进程退出。
#[tauri::command]
pub async fn install_update(
    app_handle: AppHandle,
    state: State<'_, Arc<AppState>>,
    path: String,
) -> Result<(), String> {
    let installer = PathBuf::from(&path);
    if !installer.exists() {
        return Err(format!("安装包不存在: {}", path));
    }

    let current_exe = env::current_exe()
        .map_err(|e| format!("获取当前程序路径失败: {}", e))?;

    // 退出前落盘，避免重启过程中丢失数据
    if let Err(e) = crate::core::data_store::save_all_data(&state.datastore, state.history.clone())
    {
        error!("退出前保存数据失败: {}", e);
    }

    launch_installer(&installer, &current_exe)?;

    info!("Update installer launched, exiting application");
    app_handle.exit(0);
    Ok(())
}

/// 落一个批处理并后台启动，由它负责等待、静默安装与重启
#[cfg(target_os = "windows")]
fn launch_installer(
    installer: &std::path::Path,
    current_exe: &std::path::Path,
) -> Result<(), String> {
    let script_path = env::temp_dir().join("snipjet_update.bat");
    let script = format!(
        "@echo off\r\n\
         ping -n 3 127.0.0.1 > nul\r\n\
         start \"\" /wait \"{}\" /S\r\n\
         start \"\" \"{}\"\r\n\
         del \"%~f0\"\r\n",
        installer.display(),
        current_exe.display()
    );
    fs::write(&script_path, script).map_err(|e| format!("写入更新脚本失败: {}", e))?;

    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    Command::new("cmd")
        .arg("/C")
        .arg(&script_path)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动安装程序失败: {}", e))?;
    Ok(())
}

/// 非 Windows 平台：直接打开安装包，由用户手动完成安装
#[cfg(not(target_os = "windows"))]
fn launch_installer(
    installer: &std::path::Path,
    _current_exe: &std::path::Path,
) -> Result<(), String> {
    Command::new(installer)
        .spawn()
        .map_err(|e| format!("启动安装程序失败: {}", e))?;
    Ok(())
}
