use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use log::info;
use rusqlite::{Connection, params};

use crate::common::models::{ClipboardFormat, ClipboardItem};

/// 数据库文件名
const DB_FILE: &str = "snipjet.db";

/// 数据库管理器
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

/// 被清理掉的历史行里与图片文件有关的信息。
/// 行删除之后就查不到了，上层只能靠这里带回来的 format / content
/// 判断某个图片文件是否已经没有任何行引用、可以删除。
#[derive(Debug, Clone)]
pub struct DeletedItem {
    pub id: String,
    pub format: ClipboardFormat,
    /// 图片行是图片的相对路径；其余格式用不到，这里留空，
    /// 免得清理时把大段正文一起读进内存。
    pub content: String,
}

impl Database {
    /// 创建新的数据库连接
    pub fn new(app_data_dir: &PathBuf) -> Result<Self, String> {
        let db_path = app_data_dir.join(DB_FILE);

        let conn = Connection::open(&db_path)
            .map_err(|e| format!("Failed to open database: {}", e))?;

        // 启用外键约束
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|e| format!("Failed to enable foreign keys: {}", e))?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
        };

        db.init_schema()?;

        Ok(db)
    }

    /// 初始化数据库 schema
    fn init_schema(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        conn.execute_batch(
            r#"
            -- 剪贴板历史表
            CREATE TABLE IF NOT EXISTS clipboard_items (
                id TEXT PRIMARY KEY,
                format TEXT NOT NULL,
                content TEXT NOT NULL,
                preview TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                word_count INTEGER NOT NULL DEFAULT 0
            );

            -- 收藏表（独立存储，与历史表完全分离）
            CREATE TABLE IF NOT EXISTS favorites (
                id TEXT PRIMARY KEY,
                format TEXT NOT NULL,
                content TEXT NOT NULL,
                preview TEXT NOT NULL,
                timestamp INTEGER NOT NULL,
                word_count INTEGER NOT NULL DEFAULT 0,
                favorited_at INTEGER NOT NULL
            );

            -- 历史元数据表
            CREATE TABLE IF NOT EXISTS clipboard_metadata (
                item_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (item_id, key),
                FOREIGN KEY (item_id) REFERENCES clipboard_items(id) ON DELETE CASCADE
            );

            -- 收藏元数据表
            CREATE TABLE IF NOT EXISTS favorites_metadata (
                item_id TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (item_id, key),
                FOREIGN KEY (item_id) REFERENCES favorites(id) ON DELETE CASCADE
            );

            -- 索引
            CREATE INDEX IF NOT EXISTS idx_clipboard_timestamp ON clipboard_items(timestamp DESC);
            CREATE INDEX IF NOT EXISTS idx_favorites_favorited_at ON favorites(favorited_at DESC);
            "#
        ).map_err(|e| format!("Failed to initialize schema: {}", e))?;

        Ok(())
    }

    /// 检查剪贴板历史表是否为空
    pub fn is_history_empty(&self) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM clipboard_items",
            [],
            |row| row.get(0)
        ).map_err(|e| format!("Failed to count items: {}", e))?;

        Ok(count == 0)
    }

    /// 保存剪贴板历史（全量替换）
    pub fn save_clipboard_history(&self, history: &[ClipboardItem]) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let tx = conn.transaction()
            .map_err(|e| format!("Failed to begin transaction: {}", e))?;

        // 清空现有数据
        tx.execute("DELETE FROM clipboard_items", [])
            .map_err(|e| format!("Failed to clear clipboard_items: {}", e))?;

        // 插入所有项目
        for item in history {
            let format_str = format_to_string(&item.format);

            tx.execute(
                "INSERT INTO clipboard_items (id, format, content, preview, timestamp, word_count)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    item.id,
                    format_str,
                    item.content,
                    item.preview,
                    item.timestamp,
                    item.word_count as i32
                ],
            ).map_err(|e| format!("Failed to insert clipboard item: {}", e))?;

            // 插入元数据
            for (key, value) in &item.metadata {
                tx.execute(
                    "INSERT INTO clipboard_metadata (item_id, key, value) VALUES (?1, ?2, ?3)",
                    params![item.id, key, value],
                ).map_err(|e| format!("Failed to insert metadata: {}", e))?;
            }
        }

        tx.commit().map_err(|e| format!("Failed to commit transaction: {}", e))?;

        info!("Saved {} clipboard items to database", history.len());
        Ok(())
    }

    /// 加载剪贴板历史
    pub fn load_clipboard_history(&self) -> Result<Vec<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let mut stmt = conn.prepare(
            "SELECT id, format, content, preview, timestamp, word_count
             FROM clipboard_items ORDER BY timestamp DESC"
        ).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let items = stmt.query_map([], |row| {
            Ok(ClipboardItem {
                id: row.get(0)?,
                format: parse_format(&row.get::<_, String>(1)?),
                content: row.get(2)?,
                preview: row.get(3)?,
                timestamp: row.get(4)?,
                word_count: row.get::<_, i32>(5)? as usize,
                metadata: std::collections::HashMap::new(),
                is_favorite: false, // 历史表不再存储收藏状态，默认 false
            })
        }).map_err(|e| format!("Failed to query items: {}", e))?;

        let mut result: Vec<ClipboardItem> = items.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to collect items: {}", e))?;

        // 加载每个项目的元数据
        for item in &mut result {
            item.metadata = self.load_metadata_internal(&conn, &item.id)?;
        }

        info!("Loaded {} clipboard items from database", result.len());
        Ok(result)
    }

    /// 加载单个项目的元数据
    fn load_metadata_internal(&self, conn: &Connection, item_id: &str) -> Result<std::collections::HashMap<String, String>, String> {
        let mut stmt = conn.prepare(
            "SELECT key, value FROM clipboard_metadata WHERE item_id = ?1"
        ).map_err(|e| format!("Failed to prepare metadata statement: {}", e))?;

        let pairs = stmt.query_map([item_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }).map_err(|e| format!("Failed to query metadata: {}", e))?;

        let mut metadata = std::collections::HashMap::new();
        for pair in pairs {
            let (key, value) = pair.map_err(|e| format!("Failed to get metadata pair: {}", e))?;
            metadata.insert(key, value);
        }

        Ok(metadata)
    }

    /// 获取单个项目
    pub fn get_item(&self, id: &str) -> Result<Option<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let mut stmt = conn.prepare(
            "SELECT id, format, content, preview, timestamp, word_count
             FROM clipboard_items WHERE id = ?1"
        ).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let result = stmt.query_row([id], |row| {
            Ok(ClipboardItem {
                id: row.get(0)?,
                format: parse_format(&row.get::<_, String>(1)?),
                content: row.get(2)?,
                preview: row.get(3)?,
                timestamp: row.get(4)?,
                word_count: row.get::<_, i32>(5)? as usize,
                metadata: std::collections::HashMap::new(),
                is_favorite: false, // 历史表不再存储收藏状态，默认 false
            })
        });

        match result {
            Ok(mut item) => {
                item.metadata = self.load_metadata_internal(&conn, &item.id)?;
                Ok(Some(item))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(format!("Failed to get item: {}", e)),
        }
    }

    /// 删除单个项目
    pub fn delete_item(&self, id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        conn.execute("DELETE FROM clipboard_items WHERE id = ?1", [id])
            .map_err(|e| format!("Failed to delete item: {}", e))?;

        info!("Deleted clipboard item {}", id);
        Ok(())
    }

    /// 清空所有历史
    pub fn clear_history(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        conn.execute("DELETE FROM clipboard_items", [])
            .map_err(|e| format!("Failed to clear history: {}", e))?;

        info!("Cleared all clipboard history");
        Ok(())
    }

    /// 按当前预览上限重算存量预览（历史表与收藏表，仅文本类格式）。
    ///
    /// 逐行重算并与库中预览比较，只有不一致才写回：因此上调、下调上限都能
    /// 正确刷新存量，而预览已是最新的行不会产生写入。返回更新的行数。
    pub fn refresh_previews(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;
        let mut updated = 0usize;

        for table in ["clipboard_items", "favorites"] {
            let rows: Vec<(String, String, String, String)> = {
                let mut stmt = conn
                    .prepare(&format!(
                        "SELECT id, format, content, preview FROM {}",
                        table
                    ))
                    .map_err(|e| format!("Failed to prepare preview scan: {}", e))?;

                let mapped = stmt
                    .query_map([], |row| {
                        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                    })
                    .map_err(|e| format!("Failed to scan previews: {}", e))?;

                mapped.filter_map(|r| r.ok()).collect()
            };

            for (id, format_str, content, old_preview) in rows {
                let format = ClipboardFormat::from_db_string(&format_str);
                let preview = match ClipboardItem::preview_for(&format, &content) {
                    Some(p) => p,
                    None => continue,
                };

                if preview == old_preview {
                    continue;
                }

                conn.execute(
                    &format!("UPDATE {} SET preview = ?1 WHERE id = ?2", table),
                    params![preview, id],
                )
                .map_err(|e| format!("Failed to update preview: {}", e))?;
                updated += 1;
            }
        }

        Ok(updated)
    }

    /// 按条数清理：仅保留最新的 `keep_count` 条记录。
    /// 收藏表中的项目不会被删除（即使它们对应的历史项要被清理）。
    /// 返回被删除的记录（上层要用它们的 format / content 判断图片文件能否删除）。
    pub fn delete_history_excess_by_count(
        &self,
        keep_count: usize,
    ) -> Result<Vec<DeletedItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        // 收藏 id 集合（需要排除的历史 id）
        // 只算真正收藏着的行：已取消收藏的墓碑行（favorited_at = 0）不再保护
        // 对应的历史项，否则历史会一直超出 keep_count，直到墓碑被清掉。
        let favorite_ids: std::collections::HashSet<String> = {
            let mut stmt = conn
                .prepare("SELECT id FROM favorites WHERE favorited_at > 0")
                .map_err(|e| format!("Failed to prepare favorites query: {}", e))?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(|e| format!("Failed to query favorites: {}", e))?;
            let mut set = std::collections::HashSet::new();
            for id in rows {
                if let Ok(id) = id {
                    set.insert(id);
                }
            }
            set
        };

        // 取出全部历史行，按 timestamp DESC 排序。
        // content 只对图片行取（图片的 content 是相对路径，很小），
        // 文本行的正文可能很大，清理时没必要读进来。
        let mut stmt = conn
            .prepare(
                "SELECT id, timestamp, format,
                        CASE WHEN format = 'image' THEN content ELSE '' END
                 FROM clipboard_items ORDER BY timestamp DESC",
            )
            .map_err(|e| format!("Failed to prepare history query: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    parse_format(&row.get::<_, String>(2)?),
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| format!("Failed to query history: {}", e))?;

        let mut all: Vec<(String, i64, ClipboardFormat, String)> = Vec::new();
        for r in rows {
            all.push(r.map_err(|e| format!("Failed to read history row: {}", e))?);
        }

        // 计算需要保留的非收藏条目数
        // 收藏项永远保留，其余按时间倒序保留最新 keep_count 条
        let non_favorite_count = all.iter().filter(|(id, ..)| !favorite_ids.contains(id)).count();
        let to_delete_from_non_fav = non_favorite_count.saturating_sub(keep_count);

        if to_delete_from_non_fav == 0 {
            return Ok(Vec::new());
        }

        let mut deleted: Vec<DeletedItem> = Vec::with_capacity(to_delete_from_non_fav);
        for (id, _ts, format, content) in all {
            if favorite_ids.contains(&id) {
                continue;
            }
            if deleted.len() >= to_delete_from_non_fav {
                break;
            }
            deleted.push(DeletedItem { id, format, content });
        }

        // 批量执行删除
        if !deleted.is_empty() {
            let placeholders = std::iter::repeat("?")
                .take(deleted.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "DELETE FROM clipboard_items WHERE id IN ({})",
                placeholders
            );
            let params: Vec<&dyn rusqlite::ToSql> =
                deleted.iter().map(|item| &item.id as &dyn rusqlite::ToSql).collect();
            conn.execute(&sql, params.as_slice())
                .map_err(|e| format!("Failed to delete excess history: {}", e))?;
            info!(
                "Deleted {} history items by count (keep={})",
                deleted.len(),
                keep_count
            );
        }

        Ok(deleted)
    }

    /// 按时间清理：删除 timestamp 早于 cutoff_ts 的历史记录。
    /// 收藏的项目不会被删除。
    /// 返回被删除的记录（上层要用它们的 format / content 判断图片文件能否删除）。
    pub fn delete_history_older_than(
        &self,
        cutoff_ts: i64,
    ) -> Result<Vec<DeletedItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        // 先查询出将被删除的行（用于上层清理图片文件）。
        // content 同样只对图片行取。
        let mut stmt = conn
            .prepare(
                "SELECT id, format, CASE WHEN format = 'image' THEN content ELSE '' END
                 FROM clipboard_items WHERE timestamp < ?1",
            )
            .map_err(|e| format!("Failed to prepare old history query: {}", e))?;
        let rows = stmt
            .query_map([cutoff_ts], |row| {
                Ok(DeletedItem {
                    id: row.get(0)?,
                    format: parse_format(&row.get::<_, String>(1)?),
                    content: row.get(2)?,
                })
            })
            .map_err(|e| format!("Failed to query old history: {}", e))?;
        let mut deleted: Vec<DeletedItem> = Vec::new();
        for r in rows {
            deleted.push(r.map_err(|e| format!("Failed to read old history row: {}", e))?);
        }

        if deleted.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = std::iter::repeat("?")
            .take(deleted.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "DELETE FROM clipboard_items WHERE id IN ({})",
            placeholders
        );
        let params: Vec<&dyn rusqlite::ToSql> =
            deleted.iter().map(|item| &item.id as &dyn rusqlite::ToSql).collect();
        conn.execute(&sql, params.as_slice())
            .map_err(|e| format!("Failed to delete old history: {}", e))?;
        info!(
            "Deleted {} history items older than timestamp {}",
            deleted.len(),
            cutoff_ts
        );

        Ok(deleted)
    }

    // ==================== 收藏表独立操作 ====================

    /// 检查项目是否已收藏
    pub fn is_favorite(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM favorites WHERE id = ?1 AND favorited_at > 0",
            [id],
            |row| row.get(0)
        ).map_err(|e| format!("Failed to check favorite status: {}", e))?;

        Ok(count > 0)
    }

    /// 收藏表里是否还有行引用这段内容（包含已取消收藏的墓碑行）。
    /// 图片文件名按内容哈希生成，多条记录可能共用同一个文件；墓碑行随时可能
    /// 被 restore_favorite 复活，所以清理图片文件时必须把它也算作「仍在使用」。
    pub fn favorites_reference_content(&self, content: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM favorites WHERE content = ?1",
            [content],
            |row| row.get(0)
        ).map_err(|e| format!("Failed to check favorite content reference: {}", e))?;

        Ok(count > 0)
    }

    /// 历史表里是否还有行引用这段内容。
    /// 图片文件名按内容哈希生成，重复复制同一张图会共用同一个文件，
    /// 所以删掉其中一条记录不代表这个文件就可以删了。
    pub fn history_reference_content(&self, content: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM clipboard_items WHERE content = ?1",
            [content],
            |row| row.get(0)
        ).map_err(|e| format!("Failed to check history content reference: {}", e))?;

        Ok(count > 0)
    }

    /// 添加项目到收藏表（从历史表复制）
    pub fn add_to_favorites(&self, item: &ClipboardItem) -> Result<(), String> {
        let favorited_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        self.add_to_favorites_at(item, favorited_at)
    }

    /// 按指定收藏时间（秒）添加项目到收藏表
    pub fn add_to_favorites_at(&self, item: &ClipboardItem, favorited_at: i64) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let tx = conn.transaction()
            .map_err(|e| format!("Failed to begin transaction: {}", e))?;

        let format_str = format_to_string(&item.format);

        // 插入到收藏表
        tx.execute(
            "INSERT OR REPLACE INTO favorites (id, format, content, preview, timestamp, word_count, favorited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                item.id,
                format_str,
                item.content,
                item.preview,
                item.timestamp,
                item.word_count as i32,
                favorited_at
            ],
        ).map_err(|e| format!("Failed to add to favorites: {}", e))?;

        // 复制元数据
        for (key, value) in &item.metadata {
            tx.execute(
                "INSERT OR REPLACE INTO favorites_metadata (item_id, key, value) VALUES (?1, ?2, ?3)",
                params![item.id, key, value],
            ).map_err(|e| format!("Failed to insert favorite metadata: {}", e))?;
        }

        tx.commit().map_err(|e| format!("Failed to commit transaction: {}", e))?;

        info!("Added item {} to favorites", item.id);
        Ok(())
    }

    /// 读取当前有效收藏的收藏时间（秒）
    pub fn load_favorite_times(&self) -> Result<std::collections::HashMap<String, i64>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;
        let mut stmt = conn
            .prepare("SELECT id, favorited_at FROM favorites WHERE favorited_at > 0")
            .map_err(|e| format!("Failed to prepare favorite times query: {}", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })
            .map_err(|e| format!("Failed to query favorite times: {}", e))?;
        let mut result = std::collections::HashMap::new();
        for row in rows {
            let (id, favorited_at) =
                row.map_err(|e| format!("Failed to collect favorite times: {}", e))?;
            result.insert(id, favorited_at);
        }
        Ok(result)
    }

    /// 仅向前推进有效收藏的收藏时间（秒）；已取消收藏的行（favorited_at = 0）不动
    pub fn set_favorite_time(&self, id: &str, favorited_at: i64) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;
        conn.execute(
            "UPDATE favorites
             SET favorited_at = CASE WHEN favorited_at < ?2 THEN ?2 ELSE favorited_at END
             WHERE id = ?1 AND favorited_at > 0",
            params![id, favorited_at],
        )
        .map_err(|e| format!("Failed to update favorite time: {}", e))?;
        Ok(())
    }

    /// 从收藏表移除项目
    pub fn remove_from_favorites(&self, id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        // 不物理删除，只把收藏时间清零，当作「已取消收藏」的标记。
        // 内容留在收藏表里，误点一次后还能原样恢复。
        // 物理删除会让恢复只能从历史表重新复制，而历史表按条数上限清理过，
        // 老收藏早已不在其中 —— 那样就再也收藏不回来了。
        conn.execute("UPDATE favorites SET favorited_at = 0 WHERE id = ?1", [id])
            .map_err(|e| format!("Failed to remove from favorites: {}", e))?;

        info!("Removed item {} from favorites", id);
        Ok(())
    }

    /// 复活一条被「取消收藏」标记掉的收藏（favorited_at = 0）。
    /// 内容一直留在收藏表里，这里只需要把收藏时间刷新回当前时间，
    /// 恢复后的排序也就自然回到「最近收藏的排最上面」。
    /// @returns 是否确实复活了一条
    pub fn restore_favorite(&self, id: &str) -> Result<bool, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let favorited_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        let affected = conn.execute(
            "UPDATE favorites SET favorited_at = ?2 WHERE id = ?1 AND favorited_at = 0",
            params![id, favorited_at],
        ).map_err(|e| format!("Failed to restore favorite: {}", e))?;

        if affected > 0 {
            info!("Restored item {} to favorites", id);
        }
        Ok(affected > 0)
    }

    /// 取出所有「已取消收藏」的墓碑行（favorited_at = 0）。
    /// 上层在物理删除这些行之前需要它们的 format / content，
    /// 好判断关联的图片文件能不能一起清掉。
    pub fn load_unfavorited(&self) -> Result<Vec<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let mut stmt = conn.prepare(
            "SELECT id, format, content, preview, timestamp, word_count
             FROM favorites WHERE favorited_at = 0"
        ).map_err(|e| format!("Failed to prepare unfavorited query: {}", e))?;

        let items = stmt.query_map([], |row| {
            Ok(ClipboardItem {
                id: row.get(0)?,
                format: parse_format(&row.get::<_, String>(1)?),
                content: row.get(2)?,
                preview: row.get(3)?,
                timestamp: row.get(4)?,
                word_count: row.get::<_, i32>(5)? as usize,
                metadata: std::collections::HashMap::new(),
                is_favorite: false,
            })
        }).map_err(|e| format!("Failed to query unfavorited items: {}", e))?;

        items.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to collect unfavorited items: {}", e))
    }

    /// 清掉「已取消收藏」的墓碑行（favorited_at = 0）。
    /// 墓碑是给误点一次留的恢复余地；用户主动刷新收藏列表时，
    /// 就该落实成真正的删除，收藏表里不留已取消的残留。
    /// 关联的收藏元数据由外键级联删除。
    /// @returns 清理掉的行数
    pub fn purge_unfavorited(&self) -> Result<usize, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let affected = conn.execute("DELETE FROM favorites WHERE favorited_at = 0", [])
            .map_err(|e| format!("Failed to purge unfavorited items: {}", e))?;

        if affected > 0 {
            info!("Purged {} unfavorited items from favorites", affected);
        }
        Ok(affected)
    }

    /// 加载所有收藏
    pub fn load_favorites(&self) -> Result<Vec<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        // favorited_at 精确到秒，同一秒内收藏的多条顺序本就不确定；
        // 再按 rowid 兜底（重新收藏走 INSERT OR REPLACE，会拿到新的 rowid），
        // 保证「最近收藏的排在最上面」在列表刷新后也不乱。
        let mut stmt = conn.prepare(
            "SELECT id, format, content, preview, timestamp, word_count
             FROM favorites WHERE favorited_at > 0
             ORDER BY favorited_at DESC, rowid DESC"
        ).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let items = stmt.query_map([], |row| {
            Ok(ClipboardItem {
                id: row.get(0)?,
                format: parse_format(&row.get::<_, String>(1)?),
                content: row.get(2)?,
                preview: row.get(3)?,
                timestamp: row.get(4)?,
                word_count: row.get::<_, i32>(5)? as usize,
                metadata: std::collections::HashMap::new(),
                is_favorite: true, // 从收藏表加载的项默认是收藏状态
            })
        }).map_err(|e| format!("Failed to query favorites: {}", e))?;

        let mut result: Vec<ClipboardItem> = items.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to collect favorites: {}", e))?;

        // 加载每个收藏项的元数据
        for item in &mut result {
            item.metadata = self.load_favorite_metadata_internal(&conn, &item.id)?;
        }

        info!("Loaded {} favorites from database", result.len());
        Ok(result)
    }

    /// 从收藏表删除单个项目
    pub fn delete_favorite_item(&self, id: &str) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        // 同样只标记不物理删除（见 remove_from_favorites 的说明）：
        // 收藏视图里的「删除」等同「取消收藏」，内容要留着才能撤销
        conn.execute("UPDATE favorites SET favorited_at = 0 WHERE id = ?1", [id])
            .map_err(|e| format!("Failed to delete favorite item: {}", e))?;

        info!("Deleted favorite item {}", id);
        Ok(())
    }

    /// 从收藏表获取单个项目
    pub fn get_favorite_item(&self, id: &str) -> Result<Option<ClipboardItem>, String> {
        let conn = self.conn.lock().map_err(|e| format!("Failed to lock connection: {}", e))?;

        let mut stmt = conn.prepare(
            "SELECT id, format, content, preview, timestamp, word_count
             FROM favorites WHERE id = ?1"
        ).map_err(|e| format!("Failed to prepare statement: {}", e))?;

        let result = stmt.query_row([id], |row| {
            Ok(ClipboardItem {
                id: row.get(0)?,
                format: parse_format(&row.get::<_, String>(1)?),
                content: row.get(2)?,
                preview: row.get(3)?,
                timestamp: row.get(4)?,
                word_count: row.get::<_, i32>(5)? as usize,
                metadata: std::collections::HashMap::new(),
                is_favorite: true,
            })
        });

        match result {
            Ok(mut item) => {
                item.metadata = self.load_favorite_metadata_internal(&conn, &item.id)?;
                Ok(Some(item))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(format!("Failed to get favorite item: {}", e)),
        }
    }

    /// 加载收藏项的元数据
    fn load_favorite_metadata_internal(&self, conn: &Connection, item_id: &str) -> Result<std::collections::HashMap<String, String>, String> {
        let mut stmt = conn.prepare(
            "SELECT key, value FROM favorites_metadata WHERE item_id = ?1"
        ).map_err(|e| format!("Failed to prepare metadata statement: {}", e))?;

        let pairs = stmt.query_map([item_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        }).map_err(|e| format!("Failed to query favorite metadata: {}", e))?;

        let mut metadata = std::collections::HashMap::new();
        for pair in pairs {
            let (key, value) = pair.map_err(|e| format!("Failed to get metadata pair: {}", e))?;
            metadata.insert(key, value);
        }

        Ok(metadata)
    }

    /// 切换收藏状态（在两个表之间复制/删除）
    pub fn toggle_favorite(&self, id: &str) -> Result<bool, String> {
        let is_currently_favorite = self.is_favorite(id)?;

        if is_currently_favorite {
            // 取消收藏：从收藏表删除
            self.remove_from_favorites(id)?;
            Ok(false)
        } else {
            // 优先复活收藏表里的旧行：取消收藏时内容被留了下来，
            // 改回收藏时间即可，不必再从历史表复制。
            // 这一步让「取消收藏后再点回来」对老收藏同样有效 ——
            // 历史表按条数上限清理过，老收藏往往已经不在其中。
            if self.restore_favorite(id)? {
                return Ok(true);
            }
            // 收藏表里没有：从历史表复制到收藏表
            if let Some(item) = self.get_item(id)? {
                self.add_to_favorites(&item)?;
                Ok(true)
            } else {
                Err(format!("Item {} not found in history", id))
            }
        }
    }
}

/// 将 ClipboardFormat 转换为字符串（已迁移到 ClipboardFormat::to_db_string）
#[allow(dead_code)]
fn format_to_string(format: &ClipboardFormat) -> String {
    format.to_db_string()
}

/// 将字符串解析为 ClipboardFormat（已迁移到 ClipboardFormat::from_db_string）
#[allow(dead_code)]
fn parse_format(s: &str) -> ClipboardFormat {
    ClipboardFormat::from_db_string(s)
}
