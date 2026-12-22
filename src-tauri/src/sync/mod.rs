//! 多端同步：剪贴板历史 / 收藏 / 文本扩展规则
//!
//! - 同步即合并：客户端把本机数据 POST 到远端 `/api/sync`，远端合并后返回合并结果，
//!   客户端再与本地合并落库，因此两端最终收敛到同一份数据。
//! - 远端内置 HTTP 服务（axum），根路径提供简单 HTML 面板查看三类数据。
//! - 同步触发支持两种方式：固定时间间隔，或每复制 N 次触发一次。
//! - 合并去重：相同内容且时间差 < 5s 视为同一次复制，忽略后到者。

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::response::Html;
use axum::routing::{get, post};
use axum::{Json, Router};
use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::common::globals::lock_or_recover;
use crate::common::models::{ClipboardFormat, ClipboardItem};
use crate::core::data_store::TextExpandRuleData;
use crate::core::text_expand::TextExpander;
use crate::AppState;

/// 相同内容判定为同一次复制的时间窗口（毫秒）
pub const DEDUP_WINDOW_MS: i64 = 5000;

/// 同步配置（保存在 settings.json 的 `sync` 字段下）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncSettings {
    /// 总开关：启用后作为客户端按策略与远端同步
    pub enabled: bool,
    /// 本机监听服务端开关：是否在本机启动内置同步服务（供其他设备连接 / 浏览器面板）
    pub server_enabled: bool,
    /// 本机同步服务监听端口（其他设备同步地址 & 浏览器面板端口）；0 表示不启动
    pub server_port: u16,
    /// 远端同步地址（IP 或主机名）
    pub remote_host: String,
    /// 远端同步端口
    pub remote_port: u16,
    /// 可选 HTTP 代理，例如 http://127.0.0.1:7890；留空直连
    pub proxy: String,
    /// 同步触发方式："interval"（按时间）| "event"（按复制次数）
    pub mode: String,
    /// 定时同步间隔（秒）
    pub interval_secs: u64,
    /// 每复制多少次触发一次同步（event 模式）
    pub event_threshold: u64,
    /// 远端最多保存的条数（仅作用于剪贴板历史，收藏不受限）
    pub remote_max_items: usize,
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            server_enabled: true,
            server_port: 3210,
            remote_host: "127.0.0.1".to_string(),
            remote_port: 3210,
            proxy: String::new(),
            mode: "interval".to_string(),
            interval_secs: 60,
            event_threshold: 5,
            remote_max_items: 500,
        }
    }
}

impl SyncSettings {
    pub fn from_value(settings: &serde_json::Value) -> Self {
        let d = Self::default();
        let s = settings.get("sync");
        let get_bool = |k: &str, def: bool| {
            s.and_then(|v| v.get(k))
                .and_then(|v| v.as_bool())
                .unwrap_or(def)
        };
        let get_u64 = |k: &str, def: u64| {
            s.and_then(|v| v.get(k))
                .and_then(|v| v.as_u64())
                .unwrap_or(def)
        };
        let get_str = |k: &str, def: &str| {
            s.and_then(|v| v.get(k))
                .and_then(|v| v.as_str())
                .unwrap_or(def)
                .to_string()
        };

        let clamp_port = |p: u64| p.clamp(1, 65535) as u16;
        let server_port = get_u64("server_port", d.server_port as u64).min(65_535) as u16;
        let mode = if get_str("mode", &d.mode) == "event" {
            "event".to_string()
        } else {
            "interval".to_string()
        };

        Self {
            enabled: get_bool("enabled", d.enabled),
            server_enabled: get_bool("server_enabled", d.server_enabled),
            server_port,
            remote_host: get_str("remote_host", &d.remote_host).trim().to_string(),
            remote_port: clamp_port(get_u64("remote_port", d.remote_port as u64)),
            proxy: get_str("proxy", &d.proxy).trim().to_string(),
            mode,
            interval_secs: get_u64("interval_secs", d.interval_secs).clamp(1, 86_400),
            event_threshold: get_u64("event_threshold", d.event_threshold).clamp(1, 100_000),
            remote_max_items: get_u64("remote_max_items", d.remote_max_items as u64)
                .clamp(1, 100_000) as usize,
        }
    }
}

/// 删除标记（tombstone）：记录某条数据在什么时间被手动删除，用于让删除在设备间传播。
/// 所有时间均为毫秒时间戳。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct SyncTombstones {
    #[serde(default)]
    pub history: HashMap<String, i64>,
    #[serde(default)]
    pub favorites: HashMap<String, i64>,
    #[serde(default)]
    pub text_expand: HashMap<String, i64>,
}

impl SyncTombstones {
    /// 取并集：同一 key 取较大的删除时间
    pub fn merge(&mut self, other: &SyncTombstones) {
        merge_ts_map(&mut self.history, &other.history);
        merge_ts_map(&mut self.favorites, &other.favorites);
        merge_ts_map(&mut self.text_expand, &other.text_expand);
    }
}

fn merge_ts_map(dst: &mut HashMap<String, i64>, src: &HashMap<String, i64>) {
    for (key, ts) in src {
        dst.entry(key.clone())
            .and_modify(|existing| {
                if *ts > *existing {
                    *existing = *ts;
                }
            })
            .or_insert(*ts);
    }
}

/// 同步载荷：三类数据均携带完整内容，并附带删除标记与收藏时间
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncPayload {
    #[serde(default)]
    pub history: Vec<ClipboardItem>,
    #[serde(default)]
    pub favorites: Vec<ClipboardItem>,
    #[serde(default)]
    pub text_expand: Vec<TextExpandRuleData>,
    /// 各类数据的手动删除标记
    #[serde(default)]
    pub deleted: SyncTombstones,
    /// 当前收藏项的收藏时间（毫秒时间戳），用于与取消收藏的删除标记比较
    #[serde(default)]
    pub favorite_times: HashMap<String, i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SyncSummary {
    pub history: usize,
    pub favorites: usize,
    pub text_expand: usize,
}

/// 同步服务句柄
pub struct SyncServerHandle {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    pub port: u16,
}

impl SyncServerHandle {
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

static SYNC_SETTINGS: LazyLock<Mutex<SyncSettings>> =
    LazyLock::new(|| Mutex::new(SyncSettings::default()));
static SYNC_SERVER_HANDLE: LazyLock<Mutex<Option<SyncServerHandle>>> =
    LazyLock::new(|| Mutex::new(None));
/// 待同步的复制事件计数（event 模式使用）
static PENDING_COPY_EVENTS: AtomicU64 = AtomicU64::new(0);
/// 防止客户端同步重入
static SYNC_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
/// 上次同步尝试完成的时间（毫秒时间戳），0 表示尚未同步
static LAST_SYNC_MS: AtomicU64 = AtomicU64::new(0);
static LAST_SYNC_MESSAGE: LazyLock<Mutex<String>> = LazyLock::new(|| Mutex::new(String::new()));
/// 本机内置同步服务最近一次启动失败原因（如端口被占用）；不影响客户端同步
static SERVER_LAST_ERROR: LazyLock<Mutex<Option<String>>> = LazyLock::new(|| Mutex::new(None));
static SYNC_WORKER_STARTED: AtomicBool = AtomicBool::new(false);
/// 串行化“合并 + 落库 + 内存更新”，避免两个方向的同步互相覆盖
static APPLY_LOCK: LazyLock<Mutex<()>> = LazyLock::new(|| Mutex::new(()));

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn current_settings() -> SyncSettings {
    lock_or_recover(&SYNC_SETTINGS).clone()
}

/// 图片 / 文件条目的内容依赖本机资源（相对路径），跨端无意义，不参与同步
fn is_syncable(item: &ClipboardItem) -> bool {
    !matches!(item.format, ClipboardFormat::Image | ClipboardFormat::Files)
}

/// 合并条目列表：按 id 归并；已有同 id 时若内容相同且时间差 < 5s 则忽略后到者，
/// 否则保留时间戳较新的一条。最后按时间倒序并截断到 `max_items`。
pub fn merge_items(
    local: Vec<ClipboardItem>,
    incoming: Vec<ClipboardItem>,
    max_items: Option<usize>,
) -> Vec<ClipboardItem> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, ClipboardItem> = HashMap::new();

    for item in local.into_iter().filter(is_syncable) {
        if !map.contains_key(&item.id) {
            order.push(item.id.clone());
            map.insert(item.id.clone(), item);
        }
    }

    for item in incoming.into_iter().filter(is_syncable) {
        match map.get_mut(&item.id) {
            Some(existing) => {
                let same_content = existing.content == item.content;
                let diff = (existing.timestamp - item.timestamp).abs();
                if same_content && diff < DEDUP_WINDOW_MS {
                    // 时间差 < 5s 的相同内容视为同一次复制，无视后到者
                    existing.is_favorite = existing.is_favorite || item.is_favorite;
                } else if item.timestamp > existing.timestamp {
                    // 相同内容但时间差超过窗口：以较新的时间戳为准
                    let fav = existing.is_favorite || item.is_favorite;
                    let mut updated = item;
                    updated.is_favorite = fav;
                    *existing = updated;
                } else {
                    existing.is_favorite = existing.is_favorite || item.is_favorite;
                }
            }
            None => {
                order.push(item.id.clone());
                map.insert(item.id.clone(), item);
            }
        }
    }

    let mut merged: Vec<ClipboardItem> = order
        .into_iter()
        .filter_map(|id| map.remove(&id))
        .collect();
    merged.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    if let Some(max) = max_items {
        if max > 0 && merged.len() > max {
            merged.truncate(max);
        }
    }
    merged
}

/// 合并文本扩展规则：以 key（触发词）为唯一标识，同 key 内容冲突时取
/// (updated_at, date, content, group, description) 字典序更大的一方，保证两端结果一致。
pub fn merge_text_expand_rules(
    local: Vec<TextExpandRuleData>,
    incoming: Vec<TextExpandRuleData>,
) -> Vec<TextExpandRuleData> {
    let mut result = local;
    for rule in incoming {
        match result.iter_mut().find(|r| r.key == rule.key) {
            Some(existing) => {
                let same = existing.content == rule.content
                    && existing.group == rule.group
                    && existing.description == rule.description
                    && existing.date == rule.date
                    && existing.updated_at == rule.updated_at;
                if !same {
                    let existing_key = (
                        existing.updated_at,
                        existing.date.as_str(),
                        existing.content.as_str(),
                        existing.group.as_str(),
                        existing.description.as_str(),
                    );
                    let incoming_key = (
                        rule.updated_at,
                        rule.date.as_str(),
                        rule.content.as_str(),
                        rule.group.as_str(),
                        rule.description.as_str(),
                    );
                    if incoming_key > existing_key {
                        *existing = rule;
                    }
                }
            }
            None => result.push(rule),
        }
    }
    result
}

/// 应用历史删除标记：删除时间 >= 条目时间戳的条目视为已删除（过滤掉）；
/// 条目时间戳更新（删除后又重新复制）则保留并清除该删除标记。
/// 最后按时间倒序并截断到 `max_items`。
fn finalize_history(
    mut merged: Vec<ClipboardItem>,
    tombstones: &mut SyncTombstones,
    max_items: Option<usize>,
) -> Vec<ClipboardItem> {
    merged.retain(|item| match tombstones.history.get(&item.id).copied() {
        Some(deleted_at) if item.timestamp <= deleted_at => false,
        Some(_) => {
            // 删除之后又产生了更新的一次复制，删除标记失效
            tombstones.history.remove(&item.id);
            true
        }
        None => true,
    });
    merged.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    if let Some(max) = max_items {
        if max > 0 && merged.len() > max {
            merged.truncate(max);
        }
    }
    merged
}

/// 应用收藏删除标记：收藏时间 <= 删除时间视为已取消收藏（过滤掉）；
/// 删除之后重新收藏（收藏时间更新）则保留并清除该删除标记。
fn finalize_favorites(
    merged: Vec<ClipboardItem>,
    tombstones: &mut SyncTombstones,
    favorite_times: &mut HashMap<String, i64>,
) -> Vec<ClipboardItem> {
    let mut result = Vec::new();
    for item in merged {
        let fav_time = favorite_times
            .get(&item.id)
            .copied()
            .unwrap_or(item.timestamp);
        match tombstones.favorites.get(&item.id).copied() {
            Some(deleted_at) if fav_time <= deleted_at => {
                favorite_times.remove(&item.id);
            }
            Some(_) => {
                tombstones.favorites.remove(&item.id);
                favorite_times.insert(item.id.clone(), fav_time);
                result.push(item);
            }
            None => {
                favorite_times.insert(item.id.clone(), fav_time);
                result.push(item);
            }
        }
    }
    result
}

/// 应用文本扩展删除标记：规则更新时间 <= 删除时间则视为已删除；
/// 删除之后重新新增/修改过（updated_at 更新）则保留并清除删除标记。
fn finalize_rules(
    mut merged: Vec<TextExpandRuleData>,
    tombstones: &mut SyncTombstones,
) -> Vec<TextExpandRuleData> {
    merged.retain(|rule| match tombstones.text_expand.get(&rule.key).copied() {
        Some(deleted_at) if rule.updated_at <= deleted_at => false,
        Some(_) => {
            tombstones.text_expand.remove(&rule.key);
            true
        }
        None => true,
    });
    merged
}

fn history_differs(a: &[ClipboardItem], b: &[ClipboardItem]) -> bool {
    if a.len() != b.len() {
        return true;
    }
    a.iter().zip(b.iter()).any(|(x, y)| {
        x.id != y.id
            || x.timestamp != y.timestamp
            || x.content != y.content
            || x.preview != y.preview
            || x.is_favorite != y.is_favorite
    })
}

fn favorites_differ(a: &[ClipboardItem], b: &[ClipboardItem]) -> bool {
    if a.len() != b.len() {
        return true;
    }
    let mut a_ids: Vec<&str> = a.iter().map(|i| i.id.as_str()).collect();
    let mut b_ids: Vec<&str> = b.iter().map(|i| i.id.as_str()).collect();
    a_ids.sort_unstable();
    b_ids.sort_unstable();
    a_ids != b_ids
}

fn rules_equal(a: &[TextExpandRuleData], b: &[TextExpandRuleData]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b.iter()).all(|(x, y)| {
        x.key == y.key
            && x.content == y.content
            && x.group == y.group
            && x.description == y.description
            && x.date == y.date
            && x.updated_at == y.updated_at
    })
}

fn reload_text_expander(app_handle: &tauri::AppHandle) {
    if let Some(expander_state) = app_handle.try_state::<Arc<Mutex<TextExpander>>>() {
        let expander = lock_or_recover(&expander_state);
        expander.reload_rules(app_handle);
    }
}

/// 把 incoming 与本地数据合并、落库、刷新内存并通知前端。
/// 返回两端合并后的完整数据（服务端响应与客户端应用共用该函数）。
pub fn apply_and_build_merged(
    state: &Arc<AppState>,
    incoming: SyncPayload,
    max_items: Option<usize>,
) -> Result<SyncPayload, String> {
    let _apply_guard = lock_or_recover(&APPLY_LOCK);

    let local_history = lock_or_recover(&state.history).clone();
    let local_favorites = lock_or_recover(&state.favorites).clone();
    let local_tombstones = state.datastore.load_sync_tombstones();
    let local_favorite_times = state.datastore.load_favorite_times().unwrap_or_default();

    // 删除标记取并集（同一 key 取较新的删除时间）
    let mut tombstones = local_tombstones.clone();
    tombstones.merge(&incoming.deleted);

    // 1. 剪贴板历史：先按 id 合并，再应用删除标记与远端条数上限
    let merged_history_raw = merge_items(local_history.clone(), incoming.history, None);
    let mut merged_history = finalize_history(merged_history_raw, &mut tombstones, max_items);

    // 2. 收藏：合并收藏时间，再按 id 合并并应用删除标记
    let mut favorite_times = local_favorite_times.clone();
    for (id, ts) in incoming.favorite_times {
        favorite_times
            .entry(id)
            .and_modify(|existing| {
                if ts > *existing {
                    *existing = ts;
                }
            })
            .or_insert(ts);
    }
    for item in local_favorites.iter().chain(incoming.favorites.iter()) {
        favorite_times.entry(item.id.clone()).or_insert(item.timestamp);
    }
    let merged_favorites_raw = merge_items(local_favorites.clone(), incoming.favorites, None);
    let mut merged_favorites =
        finalize_favorites(merged_favorites_raw, &mut tombstones, &mut favorite_times);

    // 收藏状态以收藏表为准，统一规范化
    let favorite_ids: HashSet<String> = merged_favorites.iter().map(|f| f.id.clone()).collect();
    for item in merged_history.iter_mut() {
        item.is_favorite = favorite_ids.contains(&item.id);
    }
    for item in merged_favorites.iter_mut() {
        item.is_favorite = true;
    }

    let history_changed = history_differs(&local_history, &merged_history);
    if history_changed {
        state.datastore.save_clipboard_history(&merged_history)?;
        let mut history_lock = lock_or_recover(&state.history);
        *history_lock = merged_history.clone();
    }

    let local_favorite_ids: HashSet<String> =
        local_favorites.iter().map(|f| f.id.clone()).collect();
    for fav in merged_favorites.iter() {
        let ft = favorite_times
            .get(&fav.id)
            .copied()
            .unwrap_or(fav.timestamp);
        if !local_favorite_ids.contains(&fav.id) {
            // 远端合并新增的收藏：保留其收藏时间写入收藏表
            if let Err(e) = state.datastore.add_to_favorites_at(fav, ft) {
                warn!("同步新增收藏写入失败 ({}): {}", fav.id, e);
            }
        } else if let Err(e) = state.datastore.set_favorite_time(&fav.id, ft) {
            warn!("同步更新收藏时间失败 ({}): {}", fav.id, e);
        }
    }
    // 本地收藏但已被远端删除标记移除的：同步取消收藏
    for fav in local_favorites.iter() {
        if !favorite_ids.contains(&fav.id) {
            if let Err(e) = state.datastore.delete_favorite_item(&fav.id) {
                warn!("同步移除收藏失败 ({}): {}", fav.id, e);
            }
        }
    }
    let favorites_changed = favorites_differ(&local_favorites, &merged_favorites);
    if favorites_changed {
        let mut favorites_lock = lock_or_recover(&state.favorites);
        *favorites_lock = merged_favorites.clone();
    }

    // 3. 文本扩展规则：合并后应用删除标记
    let local_rules = state.datastore.load_text_expand_rules().unwrap_or_default();
    let merged_rules_raw = merge_text_expand_rules(local_rules.clone(), incoming.text_expand);
    let merged_rules = finalize_rules(merged_rules_raw, &mut tombstones);
    let rules_changed = !rules_equal(&local_rules, &merged_rules);
    if rules_changed {
        state.datastore.save_text_expand_rules(&merged_rules)?;
        reload_text_expander(&state.app_handle);
    }

    // 4. 删除标记归一化后落盘（已失效的标记在 finalize 中被移除）
    if tombstones != local_tombstones {
        if let Err(e) = state.datastore.save_sync_tombstones(&tombstones) {
            warn!("同步删除标记落盘失败: {}", e);
        }
    }

    // 5. 通知前端刷新
    if history_changed || favorites_changed || rules_changed {
        if history_changed || favorites_changed {
            let list_items: Vec<ClipboardItem> = merged_history
                .iter()
                .map(|it| it.to_list_item())
                .collect();
            let payload = serde_json::json!({
                "type": "state-changed",
                "items": list_items
            });
            if let Err(e) = state.app_handle.emit("clipboard-update", &payload) {
                error!("Event emit error: {:?}", e);
            }
        }
        let _ = state
            .app_handle
            .emit("sync-updated", serde_json::json!({"source": "sync"}));
    }

    // 只保留仍有效的收藏时间
    let favorite_times_out: HashMap<String, i64> = favorite_times
        .into_iter()
        .filter(|(id, _)| favorite_ids.contains(id))
        .collect();

    Ok(SyncPayload {
        history: merged_history,
        favorites: merged_favorites,
        text_expand: merged_rules,
        deleted: tombstones,
        favorite_times: favorite_times_out,
    })
}

fn build_local_payload(state: &AppState) -> SyncPayload {
    let history = lock_or_recover(&state.history)
        .iter()
        .filter(|i| is_syncable(i))
        .cloned()
        .collect();
    let favorites = lock_or_recover(&state.favorites)
        .iter()
        .filter(|i| is_syncable(i))
        .cloned()
        .collect();
    let text_expand = state.datastore.load_text_expand_rules().unwrap_or_default();
    let deleted = state.datastore.load_sync_tombstones();
    let favorite_times = state.datastore.load_favorite_times().unwrap_or_default();
    SyncPayload {
        history,
        favorites,
        text_expand,
        deleted,
        favorite_times,
    }
}

fn build_http_client(settings: &SyncSettings) -> Result<reqwest::Client, String> {
    build_http_client_with_timeout(settings, 30)
}

fn build_http_client_with_timeout(
    settings: &SyncSettings,
    timeout_secs: u64,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .user_agent("SnipJet-Sync")
        .timeout(Duration::from_secs(timeout_secs));
    let proxy = settings.proxy.trim();
    if proxy.is_empty() {
        // 不走系统环境变量代理，避免局域网地址被代理劫持
        builder = builder.no_proxy();
    } else {
        let p = reqwest::Proxy::all(proxy).map_err(|e| format!("代理地址无效: {}", e))?;
        builder = builder.proxy(p);
    }
    builder
        .build()
        .map_err(|e| format!("初始化同步请求客户端失败: {}", e))
}

fn remote_base_url(settings: &SyncSettings) -> String {
    let host = settings.remote_host.trim();
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    if host.starts_with("http://") || host.starts_with("https://") {
        format!("{}:{}", host.trim_end_matches('/'), settings.remote_port)
    } else {
        format!("http://{}:{}", host, settings.remote_port)
    }
}

async fn perform_sync_inner(
    state: &Arc<AppState>,
    settings: &SyncSettings,
) -> Result<SyncSummary, String> {
    let payload = build_local_payload(state);
    let client = build_http_client(settings)?;
    let url = format!("{}/api/sync", remote_base_url(settings));

    let resp = client
        .post(&url)
        .json(&payload)
        .send()
        .await
        .map_err(|e| format!("无法连接 {}: {}", url, e))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        let first_line = body.lines().next().unwrap_or("").to_string();
        return Err(format!("远程返回错误 {}: {}", status, first_line));
    }

    let merged: SyncPayload = resp
        .json()
        .await
        .map_err(|e| format!("解析远程响应失败: {}", e))?;

    let local_cap = *lock_or_recover(&state.history_count_limit);
    let result = apply_and_build_merged(state, merged, local_cap)?;
    Ok(SyncSummary {
        history: result.history.len(),
        favorites: result.favorites.len(),
        text_expand: result.text_expand.len(),
    })
}

/// 执行一次客户端同步（推送本地 → 远端合并 → 拉回并本地合并）
pub async fn perform_sync(state: Arc<AppState>) -> Result<SyncSummary, String> {
    let settings = current_settings();
    if !settings.enabled {
        return Err("多端同步未启用".to_string());
    }
    if SYNC_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return Err("同步正在进行中".to_string());
    }
    let result = perform_sync_inner(&state, &settings).await;
    SYNC_IN_PROGRESS.store(false, Ordering::SeqCst);
    LAST_SYNC_MS.store(now_ms(), Ordering::Relaxed);

    match &result {
        Ok(s) => {
            let msg = format!(
                "同步完成：历史 {} 条 / 收藏 {} 条 / 文本扩展 {} 条",
                s.history, s.favorites, s.text_expand
            );
            *lock_or_recover(&LAST_SYNC_MESSAGE) = msg.clone();
            info!("{}", msg);
        }
        Err(e) => {
            let msg = format!("同步失败：{}", e);
            *lock_or_recover(&LAST_SYNC_MESSAGE) = msg.clone();
            warn!("{}", msg);
        }
    }
    result
}

/// 剪贴板新条目入库时调用，累计复制事件
pub fn record_copy_event() {
    PENDING_COPY_EVENTS.fetch_add(1, Ordering::Relaxed);
}

fn sync_worker(state: Arc<AppState>) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;

            let settings = current_settings();
            if !settings.enabled {
                PENDING_COPY_EVENTS.store(0, Ordering::Relaxed);
                LAST_SYNC_MS.store(0, Ordering::Relaxed);
                continue;
            }
            if SYNC_IN_PROGRESS.load(Ordering::Relaxed) {
                continue;
            }

            let now = now_ms();
            let should_sync = if settings.mode == "event" {
                PENDING_COPY_EVENTS.load(Ordering::Relaxed) >= settings.event_threshold.max(1)
            } else {
                let interval_ms = settings.interval_secs.max(1).saturating_mul(1000);
                let last = LAST_SYNC_MS.load(Ordering::Relaxed);
                last == 0 || now.saturating_sub(last) >= interval_ms
            };

            if should_sync {
                if settings.mode == "event" {
                    PENDING_COPY_EVENTS.store(0, Ordering::Relaxed);
                }
                if let Err(e) = perform_sync(state.clone()).await {
                    warn!("定时/事件同步失败: {}", e);
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// HTTP 服务端（axum）
// ---------------------------------------------------------------------------

/// 远端部署方式教程/提示词（随 Release 一同打包发布）
const REMOTE_DEPLOY_PROMPT: &str =
    include_str!("../../../docs/remote-sync-deploy-prompt.md");

/// 远端存储的 `info` 信息键内容：部署方式、版本与部署提示词
fn deploy_info_json() -> serde_json::Value {
    serde_json::json!({
        "deploy_mode": "standalone",
        "version": env!("CARGO_PKG_VERSION"),
        "deploy_prompt": REMOTE_DEPLOY_PROMPT,
    })
}

const SYNC_PANEL_HTML: &str = r##"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>SnipJet 同步面板</title>
<style>
  :root { color-scheme: light dark; }
  * { box-sizing: border-box; }
  body { margin: 0; font-family: -apple-system, "Segoe UI", "Microsoft YaHei", sans-serif; background: #f5f6f8; color: #1f2328; }
  header { position: sticky; top: 0; display: flex; align-items: center; gap: 12px; padding: 14px 20px; background: #ffffff; border-bottom: 1px solid #e5e7eb; z-index: 2; }
  header h1 { font-size: 18px; margin: 0; }
  header .meta { flex: 1; font-size: 12px; color: #6b7280; }
  button { padding: 6px 14px; border: 1px solid #d1d5db; border-radius: 6px; background: #fff; cursor: pointer; font-size: 13px; }
  button:hover { background: #f3f4f6; }
  main { max-width: 1100px; margin: 0 auto; padding: 18px 20px 60px; display: grid; gap: 18px; }
  section { background: #fff; border: 1px solid #e5e7eb; border-radius: 10px; padding: 14px 16px; }
  section h2 { font-size: 15px; margin: 0 0 12px; display: flex; align-items: center; gap: 8px; }
  .count { font-size: 12px; font-weight: 400; color: #6b7280; background: #f3f4f6; border-radius: 999px; padding: 1px 8px; }
  .list { display: grid; gap: 10px; }
  .card { border: 1px solid #e5e7eb; border-radius: 8px; padding: 10px 12px; background: #fafafa; }
  .card .top { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; font-size: 12px; color: #6b7280; margin-bottom: 6px; }
  .tag { padding: 1px 6px; border-radius: 4px; background: #e8f0fe; color: #1a56db; font-size: 11px; }
  .tag.fav { background: #fde8ef; color: #b4235a; }
  .card pre { margin: 0; white-space: pre-wrap; word-break: break-word; font-family: ui-monospace, Consolas, monospace; font-size: 12.5px; line-height: 1.5; max-height: 220px; overflow: auto; }
  .empty { font-size: 13px; color: #9ca3af; padding: 6px 0; }
  .prompt-tip { font-size: 12px; color: #6b7280; margin-bottom: 8px; display: flex; align-items: center; gap: 10px; flex-wrap: wrap; }
  #deploy-prompt { max-height: 420px; background: transparent; }
  .copy-btn { padding: 3px 10px; font-size: 12px; }
  @media (prefers-color-scheme: dark) {
    body { background: #111827; color: #e5e7eb; }
    header, section { background: #1f2937; border-color: #374151; }
    button { background: #374151; border-color: #4b5563; color: #e5e7eb; }
    button:hover { background: #4b5563; }
    .card { background: #111827; border-color: #374151; }
    .count { background: #374151; color: #d1d5db; }
    .tag { background: #1e3a8a; color: #bfdbfe; }
    .tag.fav { background: #831843; color: #fbcfe8; }
  }
</style>
</head>
<body>
<header>
  <h1>SnipJet 同步面板</h1>
  <div class="meta" id="meta">加载中…</div>
  <button id="refresh">刷新</button>
</header>
<main>
  <section>
    <h2>剪贴板历史 <span class="count" id="history-count">0</span></h2>
    <div class="list" id="history"></div>
  </section>
  <section>
    <h2>收藏 <span class="count" id="favorites-count">0</span></h2>
    <div class="list" id="favorites"></div>
  </section>
  <section>
    <h2>文本扩展 <span class="count" id="expand-count">0</span></h2>
    <div class="list" id="expand"></div>
  </section>
  <section>
    <h2>远端部署方式 <span class="count" id="deploy-version">-</span></h2>
    <div class="prompt-tip">
      <span>独立远端服务端部署教程 / 提示词，可复制给 AI 编码代理直接执行：</span>
      <button id="copy-prompt" class="copy-btn" type="button">复制提示词</button>
    </div>
    <pre id="deploy-prompt">加载中…</pre>
  </section>
</main>
<script>
const $ = (id) => document.getElementById(id);
function el(tag, cls, text) {
  const node = document.createElement(tag);
  if (cls) node.className = cls;
  if (text !== undefined && text !== null) node.textContent = String(text);
  return node;
}
function fmtTime(ms) {
  if (!ms) return "-";
  try { return new Date(Number(ms)).toLocaleString(); } catch (e) { return String(ms); }
}
function makeCard(metaParts, content) {
  const card = el("div", "card");
  const top = el("div", "top");
  for (const part of metaParts) {
    if (!part) continue;
    if (part.tag) top.appendChild(el("span", "tag" + (part.fav ? " fav" : ""), part.tag));
    else top.appendChild(el("span", "", part));
  }
  card.appendChild(top);
  card.appendChild(el("pre", "", content));
  return card;
}
function renderItems(container, items, opts) {
  container.innerHTML = "";
  if (!Array.isArray(items) || items.length === 0) {
    container.appendChild(el("div", "empty", opts.empty));
    return;
  }
  for (const item of items) {
    const parts = [
      { tag: item.format || "text" },
      item.word_count ? ("字数 " + item.word_count) : "",
      fmtTime(item.timestamp),
      opts.withFavorite && item.is_favorite ? { tag: "收藏", fav: true } : "",
      item.id ? ("#" + String(item.id).slice(0, 10)) : ""
    ];
    container.appendChild(makeCard(parts, item.content || item.preview || ""));
  }
}
function renderRules(container, rules) {
  container.innerHTML = "";
  if (!Array.isArray(rules) || rules.length === 0) {
    container.appendChild(el("div", "empty", "暂无文本扩展规则"));
    return;
  }
  for (const rule of rules) {
    const parts = [
      { tag: rule.key || "(空触发词)" },
      rule.group ? ("分组 " + rule.group) : "",
      rule.description || "",
      rule.date || ""
    ];
    container.appendChild(makeCard(parts, rule.content || ""));
  }
}
async function load() {
  $("meta").textContent = "加载中…";
  try {
    const res = await fetch("/api/data", { cache: "no-store" });
    if (!res.ok) throw new Error("HTTP " + res.status);
    const data = await res.json();
    const history = Array.isArray(data.history) ? data.history : [];
    const favorites = Array.isArray(data.favorites) ? data.favorites : [];
    const rules = Array.isArray(data.text_expand) ? data.text_expand : [];
    $("history-count").textContent = history.length;
    $("favorites-count").textContent = favorites.length;
    $("expand-count").textContent = rules.length;
    renderItems($("history"), history, { empty: "暂无剪贴板历史", withFavorite: false });
    renderItems($("favorites"), favorites, { empty: "暂无收藏", withFavorite: false });
    renderRules($("expand"), rules);
    const info = data.info || {};
    $("deploy-version").textContent = (info.deploy_mode || "standalone") + " · v" + (info.version || "-");
    $("deploy-prompt").textContent = info.deploy_prompt || "暂无部署说明";
    $("meta").textContent = "服务时间：" + fmtTime(data.server_time) + " · 每 5 秒自动刷新";
  } catch (e) {
    $("meta").textContent = "加载失败：" + (e && e.message ? e.message : e);
  }
}
$("refresh").addEventListener("click", load);
$("copy-prompt").addEventListener("click", async () => {
  const btn = $("copy-prompt");
  const text = $("deploy-prompt").textContent || "";
  let ok = false;
  try {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      ok = true;
    }
  } catch (e) {}
  if (!ok) {
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.style.position = "fixed";
    ta.style.opacity = "0";
    document.body.appendChild(ta);
    ta.select();
    try { ok = document.execCommand("copy"); } catch (e) {}
    document.body.removeChild(ta);
  }
  btn.textContent = ok ? "已复制" : "复制失败，请手动选择";
  setTimeout(() => { btn.textContent = "复制提示词"; }, 1800);
});
load();
setInterval(load, 5000);
</script>
</body>
</html>
"##;

async fn panel_handler() -> Html<&'static str> {
    Html(SYNC_PANEL_HTML)
}

async fn data_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let history: Vec<ClipboardItem> = lock_or_recover(&state.history)
        .iter()
        .filter(|i| is_syncable(i))
        .cloned()
        .collect();
    let favorites: Vec<ClipboardItem> = lock_or_recover(&state.favorites)
        .iter()
        .filter(|i| is_syncable(i))
        .cloned()
        .collect();
    let text_expand = state.datastore.load_text_expand_rules().unwrap_or_default();
    Json(serde_json::json!({
        "history": history,
        "favorites": favorites,
        "text_expand": text_expand,
        "info": deploy_info_json(),
        "server_time": now_ms(),
    }))
}

async fn sync_handler(
    State(state): State<Arc<AppState>>,
    Json(incoming): Json<SyncPayload>,
) -> Result<Json<SyncPayload>, (StatusCode, String)> {
    let settings = current_settings();
    let cap = if settings.remote_max_items > 0 {
        Some(settings.remote_max_items)
    } else {
        None
    };
    match apply_and_build_merged(&state, incoming, cap) {
        Ok(merged) => Ok(Json(merged)),
        Err(e) => {
            error!("Sync merge failed: {}", e);
            Err((StatusCode::INTERNAL_SERVER_ERROR, e))
        }
    }
}

fn start_sync_server(port: u16, state: Arc<AppState>) -> Result<SyncServerHandle, String> {
    let std_listener = std::net::TcpListener::bind(("0.0.0.0", port))
        .map_err(|e| format!("监听端口 {} 失败: {}", port, e))?;
    std_listener
        .set_nonblocking(true)
        .map_err(|e| format!("设置端口非阻塞失败: {}", e))?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

    let app = Router::new()
        .route("/", get(panel_handler))
        .route("/api/data", get(data_handler))
        .route("/api/sync", post(sync_handler))
        .layer(DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(state);

    tauri::async_runtime::spawn(async move {
        match tokio::net::TcpListener::from_std(std_listener) {
            Ok(listener) => {
                let served = axum::serve(listener, app)
                    .with_graceful_shutdown(async move {
                        let _ = shutdown_rx.await;
                    })
                    .await;
                if let Err(e) = served {
                    error!("Sync server stopped with error: {}", e);
                }
            }
            Err(e) => error!("Failed to start sync server listener: {}", e),
        }
    });

    Ok(SyncServerHandle {
        shutdown: Some(shutdown_tx),
        port,
    })
}

/// 根据最新设置协调同步服务端生命周期（停止 / 启动 / 换端口重启）
pub fn apply_settings(settings: &serde_json::Value, state: &Arc<AppState>) {
    let new_settings = SyncSettings::from_value(settings);
    {
        let mut guard = lock_or_recover(&SYNC_SETTINGS);
        let was_enabled = guard.enabled;
        let key_changed = guard.remote_host != new_settings.remote_host
            || guard.remote_port != new_settings.remote_port
            || guard.proxy != new_settings.proxy
            || guard.mode != new_settings.mode
            || guard.interval_secs != new_settings.interval_secs
            || guard.event_threshold != new_settings.event_threshold;
        if !new_settings.enabled {
            PENDING_COPY_EVENTS.store(0, Ordering::Relaxed);
            LAST_SYNC_MS.store(0, Ordering::Relaxed);
        } else if !was_enabled || key_changed {
            // 启用或关键同步参数变更后立即进入下一轮同步，无需等旧计时器
            LAST_SYNC_MS.store(0, Ordering::Relaxed);
        }
        *guard = new_settings.clone();
    }

    // 本机监听服务是否启用：总开关开启 + 独立服务端开关开启 + 端口非 0
    let want_server = new_settings.enabled
        && new_settings.server_enabled
        && new_settings.server_port != 0;

    let mut handle_guard = lock_or_recover(&SYNC_SERVER_HANDLE);
    if !want_server {
        if let Some(mut handle) = handle_guard.take() {
            handle.stop();
            info!("Sync server stopped");
        }
        *lock_or_recover(&SERVER_LAST_ERROR) = None;
        return;
    }

    if let Some(handle) = handle_guard.as_ref() {
        if handle.port == new_settings.server_port {
            *lock_or_recover(&SERVER_LAST_ERROR) = None;
            return;
        }
    }
    if let Some(mut handle) = handle_guard.take() {
        handle.stop();
    }

    match start_sync_server(new_settings.server_port, state.clone()) {
        Ok(handle) => {
            info!("Sync server started on port {}", new_settings.server_port);
            *handle_guard = Some(handle);
            *lock_or_recover(&SERVER_LAST_ERROR) = None;
        }
        Err(e) => {
            // 端口被占用等失败不阻塞客户端同步，仅记录为告警并在状态中展示
            warn!("Failed to start sync server: {}", e);
            *lock_or_recover(&SERVER_LAST_ERROR) = Some(e);
        }
    }
}

/// 应用启动时初始化同步：读取设置、启动服务端、拉起后台同步任务
pub fn init(state: &Arc<AppState>) {
    let settings = state
        .datastore
        .load_settings()
        .unwrap_or_else(|_| serde_json::json!({}));
    apply_settings(&settings, state);

    if !SYNC_WORKER_STARTED.swap(true, Ordering::SeqCst) {
        sync_worker(state.clone());
    }
}

/// 获取本机非回环 IPv4 地址（用于展示局域网 / Tailscale 面板地址）
fn local_ipv4_addresses() -> Vec<String> {
    let mut ips = Vec::new();
    if let Ok(socket) = std::net::UdpSocket::bind("0.0.0.0:0") {
        // UDP connect 不会发送数据包，仅用于让系统选出默认出网网卡地址
        if socket.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = socket.local_addr() {
                if let std::net::IpAddr::V4(v4) = addr.ip() {
                    if !v4.is_loopback() {
                        ips.push(v4.to_string());
                    }
                }
            }
        }
    }
    ips
}

/// 供设置页读取的同步状态
pub fn status_json() -> serde_json::Value {
    let settings = current_settings();
    let server_port = {
        let guard = lock_or_recover(&SYNC_SERVER_HANDLE);
        guard.as_ref().map(|h| h.port)
    };
    let message = lock_or_recover(&LAST_SYNC_MESSAGE).clone();
    let server_error = lock_or_recover(&SERVER_LAST_ERROR).clone();
    let mut panel_urls: Vec<String> = Vec::new();
    if let Some(port) = server_port {
        for ip in local_ipv4_addresses() {
            let url = format!("http://{}:{}/", ip, port);
            if !panel_urls.contains(&url) {
                panel_urls.push(url);
            }
        }
        let localhost = format!("http://127.0.0.1:{}/", port);
        if !panel_urls.contains(&localhost) {
            panel_urls.push(localhost);
        }
    }
    serde_json::json!({
        "enabled": settings.enabled,
        "server_enabled": settings.server_enabled && settings.server_port != 0,
        "server_configured_port": settings.server_port,
        "server_running": server_port.is_some(),
        "server_port": server_port.unwrap_or(settings.server_port),
        "server_error": server_error,
        "remote_host": settings.remote_host,
        "remote_port": settings.remote_port,
        "panel_urls": panel_urls,
        "last_sync_ms": LAST_SYNC_MS.load(Ordering::Relaxed),
        "last_message": message,
        "syncing": SYNC_IN_PROGRESS.load(Ordering::Relaxed),
        "version": env!("CARGO_PKG_VERSION"),
    })
}

/// 远端部署方式教程/提示词全文（供设置页一键复制）
pub fn deploy_prompt() -> String {
    REMOTE_DEPLOY_PROMPT.to_string()
}

/// 测试与远端同步服务端的连通性（GET /api/data），返回延迟、版本与数据条数
pub async fn test_connection(
    host: &str,
    port: u16,
    proxy: &str,
) -> Result<serde_json::Value, String> {
    let mut settings = current_settings();
    settings.remote_host = host.trim().to_string();
    settings.remote_port = port.clamp(1, 65535);
    settings.proxy = proxy.trim().to_string();
    let client = build_http_client_with_timeout(&settings, 6)?;
    let base = remote_base_url(&settings);
    let url = format!("{}/api/data", base);

    let start = std::time::Instant::now();
    let resp = client
        .get(&url)
        .send()
        .await
        .map_err(|e| format!("无法连接 {}: {}", url, e))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("远程返回错误 {}", status));
    }
    let data: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("响应不是有效的同步数据: {}", e))?;
    let latency_ms = start.elapsed().as_millis() as u64;
    let info = data.get("info").cloned().unwrap_or(serde_json::Value::Null);
    let count = |key: &str| {
        data.get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0)
    };
    Ok(serde_json::json!({
        "ok": true,
        "url": url,
        "panel_url": format!("{}/", base),
        "latency_ms": latency_ms,
        "version": info.get("version").and_then(|v| v.as_str()).unwrap_or(""),
        "deploy_mode": info.get("deploy_mode").and_then(|v| v.as_str()).unwrap_or(""),
        "history": count("history"),
        "favorites": count("favorites"),
        "text_expand": count("text_expand"),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn item(id: &str, content: &str, ts: i64) -> ClipboardItem {
        ClipboardItem {
            id: id.to_string(),
            format: ClipboardFormat::Plain,
            content: content.to_string(),
            preview: content.to_string(),
            timestamp: ts,
            word_count: content.chars().count(),
            metadata: HashMap::new(),
            is_favorite: false,
        }
    }

    #[test]
    fn dedup_within_five_seconds_ignores_duplicate() {
        let local = vec![item("a", "hello", 1_000_000)];
        let incoming = vec![item("a", "hello", 1_004_999)];
        let merged = merge_items(local, incoming, None);
        assert_eq!(merged.len(), 1);
        // 后到者被无视，保留先到者的时间戳
        assert_eq!(merged[0].timestamp, 1_000_000);
    }

    #[test]
    fn same_content_beyond_window_keeps_newer() {
        let local = vec![item("a", "hello", 1_000_000)];
        let incoming = vec![item("a", "hello", 1_006_000)];
        let merged = merge_items(local, incoming, None);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].timestamp, 1_006_000);
    }

    #[test]
    fn merge_unions_and_limits() {
        let local = vec![item("a", "A", 3000), item("b", "B", 1000)];
        let incoming = vec![item("c", "C", 2000), item("d", "D", 500)];
        let merged = merge_items(local, incoming, Some(3));
        let ids: Vec<&str> = merged.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c", "b"]);
    }

    #[test]
    fn merge_rules_conflict_picks_deterministic_winner() {
        let a = TextExpandRuleData {
            key: ":k".into(),
            content: "A".into(),
            group: "g".into(),
            description: "".into(),
            date: "2026-01-01".into(),
            updated_at: 0,
        };
        let b = TextExpandRuleData {
            content: "B".into(),
            date: "2026-01-01".into(),
            ..a.clone()
        };
        let merged_ab = merge_text_expand_rules(vec![a.clone()], vec![b.clone()]);
        let merged_ba = merge_text_expand_rules(vec![b.clone()], vec![a.clone()]);
        assert_eq!(merged_ab[0].content, merged_ba[0].content);
    }

    #[test]
    fn history_tombstone_deletes_older_item_and_keeps_recopied() {
        let merged = vec![item("old", "Old", 1_000), item("fresh", "Fresh", 9_000)];
        let mut tombstones = SyncTombstones::default();
        tombstones.history.insert("old".into(), 5_000);
        tombstones.history.insert("fresh".into(), 5_000);
        tombstones.history.insert("gone".into(), 5_000);
        let result = finalize_history(merged, &mut tombstones, None);
        let ids: Vec<&str> = result.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["fresh"]);
        // 删除后又重新复制：保留并清除标记；没有对应条目的标记保留
        assert!(!tombstones.history.contains_key("fresh"));
        assert!(tombstones.history.contains_key("old"));
        assert!(tombstones.history.contains_key("gone"));
    }

    #[test]
    fn favorite_tombstone_respects_favorite_time() {
        let merged = vec![item("a", "A", 1_000), item("b", "B", 1_000)];
        let mut tombstones = SyncTombstones::default();
        tombstones.favorites.insert("a".into(), 5_000);
        tombstones.favorites.insert("b".into(), 5_000);
        let mut times = HashMap::new();
        times.insert("a".to_string(), 4_000); // 删除前收藏 -> 应删除
        times.insert("b".to_string(), 6_000); // 删除后重新收藏 -> 应保留
        let result = finalize_favorites(merged, &mut tombstones, &mut times);
        let ids: Vec<&str> = result.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["b"]);
        assert!(tombstones.favorites.contains_key("a"));
        assert!(!tombstones.favorites.contains_key("b"));
    }

    #[test]
    fn text_expand_tombstone_deletes_and_allows_readd() {
        let old_rule = TextExpandRuleData {
            key: ":old".into(),
            content: "v".into(),
            group: "g".into(),
            description: "".into(),
            date: "2026-01-01".into(),
            updated_at: 0,
        };
        let new_rule = TextExpandRuleData {
            key: ":new".into(),
            content: "v".into(),
            group: "g".into(),
            description: "".into(),
            date: "2026-01-01".into(),
            updated_at: 6_000,
        };
        let mut tombstones = SyncTombstones::default();
        tombstones.text_expand.insert(":old".into(), 5_000);
        tombstones.text_expand.insert(":new".into(), 5_000);
        let result = finalize_rules(vec![old_rule, new_rule], &mut tombstones);
        let keys: Vec<&str> = result.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, vec![":new"]);
        assert!(tombstones.text_expand.contains_key(":old"));
        assert!(!tombstones.text_expand.contains_key(":new"));
    }
}
