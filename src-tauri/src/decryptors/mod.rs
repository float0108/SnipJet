//! 剪贴板 HTML 解密器
//!
//! 部分应用复制内容时写入的是自定义的加密 HTML（例如飞书的
//! `<lark-paste-protect data-content="...">`），原样入库后列表里只能看到一串密文。
//! 这里提供一套可扩展的解密器注册表：
//!
//! - 每个解密器实现 [`Decryptor`]，负责判断能否处理（`detect`）与还原内容（`decrypt`）；
//! - **新增解密器**：新建一个模块实现 [`Decryptor`]，再把它追加到 [`REGISTRY`] 即可，
//!   其余流程（检测、取密钥、入库明文）不需要改动；
//! - 是否启用、各解密器的密钥来自设置文件中的 `decryptors` 节：
//!   `{ "enabled": true, "keys": { "<解密器 id>": "<key>" } }`。
//!   配置在应用启动（`lib.rs`）与保存设置（`save_settings`）时同步到内存。

use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use log::{info, warn};

pub mod lark;

/// 解密后内容的落地格式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodedFormat {
    /// 存为纯文本条目
    Plain,
    /// 存为 HTML 条目（预览剥标签，详情按富文本渲染）
    Html,
}

/// 解密器还原出的内容
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedContent {
    pub format: DecodedFormat,
    pub content: String,
}

/// 单个解密器。实现必须无状态且线程安全，运行期配置（密钥）由调用方传入。
pub trait Decryptor: Send + Sync {
    /// 解密器唯一标识，同时用于在设置 `decryptors.keys` 中查找密钥
    fn id(&self) -> &'static str;

    /// 判断这段 HTML 是否是本解密器能处理的加密消息
    fn detect(&self, html: &str) -> bool;

    /// 解密并提取可读内容。`key` 来自设置（已 trim），可能为空串，由实现自行校验。
    fn decrypt(&self, html: &str, key: &str) -> Result<DecodedContent, String>;
}

/// 已注册的解密器列表。新增解密器时在这里追加实例即可。
static REGISTRY: LazyLock<Vec<Box<dyn Decryptor>>> =
    LazyLock::new(|| vec![Box::new(lark::LarkPasteProtectDecryptor)]);

/// 运行期解密器配置，来自设置文件的 `decryptors` 节
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DecryptorConfig {
    pub enabled: bool,
    /// 解密器 id -> 密钥（已 trim，空值不入表）
    pub keys: HashMap<String, String>,
}

impl DecryptorConfig {
    pub fn from_settings(settings: &serde_json::Value) -> Self {
        let section = settings.get("decryptors");
        let enabled = section
            .and_then(|s| s.get("enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        let mut keys = HashMap::new();
        if let Some(map) = section
            .and_then(|s| s.get("keys"))
            .and_then(|v| v.as_object())
        {
            for (id, value) in map {
                if let Some(key) = value.as_str() {
                    let trimmed = key.trim();
                    if !trimmed.is_empty() {
                        keys.insert(id.clone(), trimmed.to_string());
                    }
                }
            }
        }

        Self { enabled, keys }
    }
}

static CONFIG: LazyLock<RwLock<DecryptorConfig>> =
    LazyLock::new(|| RwLock::new(DecryptorConfig::default()));

fn read_config() -> DecryptorConfig {
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 用最新的设置内容刷新解密器配置（应用启动、保存设置时调用）
pub fn apply_settings(settings: &serde_json::Value) {
    let config = DecryptorConfig::from_settings(settings);
    info!(
        "Decryptors config updated: enabled={}, configured keys={}",
        config.enabled,
        config.keys.len()
    );
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = config;
}

/// 尝试用已启用的解密器还原加密 HTML。
///
/// - 未启用、没有解密器匹配或缺少密钥：返回 `None`，调用方按原 HTML 入库；
/// - 匹配到解密器但解密失败：记录告警并返回 `None`（保留原始条目，不丢数据）。
///
/// 成功时只记录解密器 id 与明文字符数，不把密文/明文写进日志。
pub fn try_decrypt(html: &str) -> Option<DecodedContent> {
    let config = read_config();
    if !config.enabled {
        return None;
    }

    for decryptor in REGISTRY.iter() {
        if !decryptor.detect(html) {
            continue;
        }
        let id = decryptor.id();
        let Some(key) = config.keys.get(id) else {
            warn!(
                "Decryptor '{}' matched an encrypted HTML item but no key is configured; keeping original HTML",
                id
            );
            return None;
        };
        match decryptor.decrypt(html, key) {
            Ok(decoded) => {
                info!(
                    "Decryptor '{}' decoded an encrypted HTML clipboard item ({} chars, {:?})",
                    id,
                    decoded.content.chars().count(),
                    decoded.format
                );
                return Some(decoded);
            }
            Err(e) => {
                warn!(
                    "Decryptor '{}' failed to decode encrypted HTML: {}; keeping original HTML",
                    id, e
                );
                return None;
            }
        }
    }

    None
}
