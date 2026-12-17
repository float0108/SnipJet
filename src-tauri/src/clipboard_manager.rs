use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clipboard_rs::{Clipboard, ClipboardContext, ClipboardHandler};
use clipboard_rs::common::RustImage;
use log::{error, info, warn};
use tauri::{AppHandle, Emitter};
use xxhash_rust::xxh3;

use crate::common::globals::{lock_or_recover, LAST_HASH, should_ignore_clipboard};
use crate::common::models::ClipboardItem;
use crate::core::data_store::DataStore;
use crate::generators::html_generator::has_markdown_syntax;

// 图片处理常量
const MAX_IMAGE_SIZE_BYTES: usize = 5 * 1024 * 1024;  // 5MB

// 时间窗口：同一操作的多个格式在此时间内到达（毫秒）
const FORMAT_DEDUP_WINDOW_MS: u64 = 500;

pub struct ClipboardManager {
    pub ctx: ClipboardContext,
    pub app_handle: AppHandle,
    pub history: Arc<Mutex<Vec<ClipboardItem>>>,
    pub history_count_limit: Arc<Mutex<Option<usize>>>,
    pub datastore: Arc<DataStore>,
    pub last_hash: String,
    pub last_event_time: Instant,
    pub last_event_has_html: bool,
}

impl ClipboardManager {
    pub fn new(
        app_handle: AppHandle,
        history: Arc<Mutex<Vec<ClipboardItem>>>,
        history_count_limit: Arc<Mutex<Option<usize>>>,
        datastore: Arc<DataStore>,
    ) -> Self {
        let ctx = ClipboardContext::new().expect("Failed to init clipboard context");
        ClipboardManager {
            ctx,
            app_handle,
            history,
            history_count_limit,
            datastore,
            last_hash: String::new(),
            last_event_time: Instant::now(),
            last_event_has_html: false,
        }
    }

    // 生成哈希工具函数 (使用 XXH3 极速哈希)
    pub fn generate_hash(content: &[u8]) -> String {
        // 直接计算 64位哈希值
        let hash = xxh3::xxh3_64(content);

        // 格式化为 16 字符的十六进制字符串 (例如: "a1b2c3d4e5f60708")
        // :016x 表示：不足16位左侧补0，使用小写字母
        format!("{:016x}", hash)
    }

    // 处理并广播新条目
    pub fn process_new_item(&self, item: ClipboardItem) {
        let app_handle = self.app_handle.clone();

        // 1. 更新 State（先在内存中操作）
        {
            let mut history_lock = lock_or_recover(&self.history);
            let max_items = *lock_or_recover(&self.history_count_limit);

            // 去重：移除相同 ID 的旧条目
            history_lock.retain(|i| i.id != item.id);

            // 插入到最前面
            history_lock.insert(0, item);

            // 限制长度
            if let Some(max) = max_items {
                if history_lock.len() > max {
                    history_lock.truncate(max);
                }
            }
        }

        // 2. 同步保存到数据库（使用缓存的 DataStore）
        let history_to_save = lock_or_recover(&self.history).clone();
        if let Err(e) = self.datastore.save_clipboard_history(&history_to_save) {
            error!("Failed to save clipboard history: {}", e);
            return;
        }

        // 记录一次复制事件（按复制次数同步模式下由此驱动）
        crate::sync::record_copy_event();

        // 3. 发送全量状态给前端
        //    列表只推送预览与元数据（文本类格式的 content 置空），
        //    避免单条超大内容在 IPC 上全量传输、解析导致界面卡死；
        //    前端需要完整内容时通过 get_clipboard_content 按需获取。
        let list_items: Vec<ClipboardItem> = history_to_save
            .iter()
            .map(|it| it.to_list_item())
            .collect();
        let payload = serde_json::json!({
            "type": "state-changed",
            "items": list_items
        });
        if let Err(e) = app_handle.emit("clipboard-update", &payload) {
            error!("Event emit error: {:?}", e);
        }

        info!("clipboard updated, history_count={}", history_to_save.len());
    }
}

impl ClipboardHandler for ClipboardManager {
    fn on_clipboard_change(&mut self) {
        // clipboard-rs 在独立线程上派发这个回调，panic 会直接 unwind 掉该线程，
        // 监听随之永久消失（且 release 构建无控制台，用户只看到剪贴板"不动了"）。
        // 这里兜住：单次事件的失败不应带走整条监听线程。
        // &mut self 不是 UnwindSafe，用 AssertUnwindSafe 明确承担这一语义——
        // panic 发生时 self 可能处于中间状态，但监听存活比单条记录丢失重要得多。
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.on_clipboard_change_inner()
        }));
        if outcome.is_err() {
            // 完整 panic 信息（含文件行号）由 lib.rs 里安装的 panic hook 写入日志，
            // 这里只记录"本次事件被丢弃、监听继续"，便于统计发生频率。
            error!("clipboard change handler panicked; event dropped, listener still alive");
        }
    }
}

impl ClipboardManager {
    fn on_clipboard_change_inner(&mut self) {
        // 检查是否应该忽略剪贴板变化（粘贴操作后的短暂禁用）
        // 修复：should_ignore_clipboard 是基于全局时间窗口的粗粒度过滤。
        // 在粘贴后立即用户又手动复制时，用户的真实复制也会被吞掉。
        // 这里依赖时间窗口是合理的（粘贴操作通常需要数十毫秒到几百毫秒完成），
        // 但下游应结合 hash 比对进一步减少误判。
        if should_ignore_clipboard() {
            return;
        }

        let now = Instant::now();
        let time_since_last = now.duration_since(self.last_event_time);
        let is_within_dedup_window = time_since_last < Duration::from_millis(FORMAT_DEDUP_WINDOW_MS);

        // --- 优先级 1: HTML ---
        if let Ok(html) = self.ctx.get_html() {
            if !html.trim().is_empty() {
                // 先修复未闭合的 HTML 标签，确保后续 hash 和内容一致
                let fixed_html = ClipboardItem::fix_unclosed_html_tags(&html);

                // 若内容是加密 HTML（如飞书 lark-paste-protect）且命中了已启用的解密器，
                // 直接按解密出的明文入库（格式由解密结果决定）；否则按原 HTML 入库。
                let (item, hash) = match crate::decryptors::try_decrypt(&fixed_html) {
                    Some(decoded) => {
                        let hash = Self::generate_hash(decoded.content.as_bytes());
                        let item = match decoded.format {
                            crate::decryptors::DecodedFormat::Html => {
                                ClipboardItem::new_html(&decoded.content, &hash)
                            }
                            crate::decryptors::DecodedFormat::Plain => {
                                ClipboardItem::new_text(&decoded.content, &hash)
                            }
                        };
                        (item, hash)
                    }
                    None => {
                        let hash = Self::generate_hash(fixed_html.as_bytes());
                        // models.rs 会自动处理预览，去掉标签显示 "[HTML] xxx"
                        let item = ClipboardItem::new_html(&fixed_html, &hash);
                        (item, hash)
                    }
                };

                // 立即更新 last_hash，防止竞态条件
                self.last_hash = hash.clone();
                {
                    let mut global_last_hash = lock_or_recover(&LAST_HASH);
                    *global_last_hash = hash.clone();
                }

                // 更新时间戳和 HTML 标志
                self.last_event_time = now;
                self.last_event_has_html = true;
                self.process_new_item(item);
                return;
            }
        }

        // --- 优先级 2: RTF (富文本) ---
        // 如果在时间窗口内已有 HTML，跳过 RTF（避免重复）
        if is_within_dedup_window && self.last_event_has_html {
            info!("Skipping RTF within dedup window (HTML already processed)");
            return;
        }

        if let Ok(rtf) = self.ctx.get_rich_text() {
            if !rtf.trim().is_empty() {
                let hash = Self::generate_hash(rtf.as_bytes());

                // 立即更新 last_hash，防止竞态条件
                self.last_hash = hash.clone();
                {
                    let mut global_last_hash = lock_or_recover(&LAST_HASH);
                    *global_last_hash = hash.clone();
                }

                // 更新时间戳，重置 HTML 标志
                self.last_event_time = now;
                self.last_event_has_html = false;
                let item = ClipboardItem::new_rtf(&rtf, &hash);
                self.process_new_item(item);
                return;
            }
        }

        // --- 优先级 3: 文件列表 (Files) ---
        if let Ok(files) = self.ctx.get_files() {
            if !files.is_empty() {
                // 对文件路径列表进行 Hash
                let joined_paths = files.join("|");
                let hash = Self::generate_hash(joined_paths.as_bytes());

                // 立即更新 last_hash，防止竞态条件
                self.last_hash = hash.clone();
                {
                    let mut global_last_hash = lock_or_recover(&LAST_HASH);
                    *global_last_hash = hash.clone();
                }

                // 更新时间戳，重置 HTML 标志
                self.last_event_time = now;
                self.last_event_has_html = false;
                let item = ClipboardItem::new_files(files, &hash);
                self.process_new_item(item);
                return;
            }
        }

        // --- 优先级 4: 纯文本 (Plain Text) ---
        if let Ok(text) = self.ctx.get_text() {
            if !text.trim().is_empty() {
                let hash = Self::generate_hash(text.as_bytes());

                // 立即更新 last_hash，防止竞态条件
                self.last_hash = hash.clone();
                {
                    let mut global_last_hash = lock_or_recover(&LAST_HASH);
                    *global_last_hash = hash.clone();
                }

                // 更新时间戳，重置 HTML 标志
                self.last_event_time = now;
                self.last_event_has_html = false;

                // 检测是否包含 Markdown 标记，如果有则标记为 markdown 格式
                // 修复：原实现用 markdown_to_html 的返回判断有无 markdown，
        // 但 markdown_to_html 仅在 has_markdown_syntax 为 true 时返回 Some。
        // 直接使用 has_markdown_syntax 更明确，且 html 生成开销更小。
                let item = if has_markdown_syntax(&text) {
                    info!("Detected Markdown syntax, storing as markdown");
                    ClipboardItem::new_markdown(&text, &hash)
                } else {
                    ClipboardItem::new_text(&text, &hash)
                };

                self.process_new_item(item);
                return;
            }
        }

        // --- 优先级 5: 图片 (Image) --- (放在最后，因为 get_image() 可能比较耗时)
        // 修复：若在 dedup 窗口内已经处理过 HTML（同一次复制 Word 会先推送 HTML 再推 image），
        // 则跳过图片，避免重复入库。
        if is_within_dedup_window && self.last_event_has_html {
            info!("Skipping Image within dedup window (HTML already processed)");
            return;
        }

        if let Ok(img) = self.ctx.get_image() {
            // 获取原始尺寸
            let (width, height) = img.get_size();

            // 转换为 PNG 字节
            let buffer = match img.to_png() {
                Ok(data) => data,
                Err(e) => {
                    error!("Failed to encode image as PNG: {:?}", e);
                    return;
                }
            };

            // 获取字节数据
            let bytes = buffer.get_bytes();

            // 大小检查
            if bytes.len() > MAX_IMAGE_SIZE_BYTES {
                warn!("Image too large ({} bytes), skipping", bytes.len());
                return;
            }

            // 使用图片数据计算 hash
            let hash = Self::generate_hash(&bytes);

            // 立即更新 last_hash，防止竞态条件
            self.last_hash = hash.clone();
            {
                let mut global_last_hash = lock_or_recover(&LAST_HASH);
                *global_last_hash = hash.clone();
            }

            // 更新时间戳，重置 HTML 标志
            self.last_event_time = now;
            self.last_event_has_html = false;

            // 保存图片文件
            match self.datastore.save_image(&hash, &bytes) {
                Ok(relative_path) => {
                    // 创建图片条目
                    let item = ClipboardItem::new_image(
                        &relative_path,
                        &hash,
                        Some(width as usize),
                        Some(height as usize),
                        Some(bytes.len()),
                    );
                    self.process_new_item(item);
                }
                Err(e) => {
                    error!("Failed to save image file: {}", e);
                }
            }
            return; // 捕获到图片后，不再处理后续格式
        }
    }
}
