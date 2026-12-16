//! 飞书（Lark）粘贴保护消息解密器
//!
//! 从飞书复制内容时，剪贴板里的 HTML 可能是：
//!
//! ```html
//! <lark-paste-protect data-content="<Base64 密文>"></lark-paste-protect>
//! ```
//!
//! 密文是 AES-256-CBC（PKCS7 填充）加密后的 JSON，IV 固定为 `_larkcustomdata_`；
//! 解密结果为 `{ "content": { "text/plain" | "text/html" | "docx/text": ... } }`。
//! 密钥由设置 `decryptors.keys.lark` 提供（64 位十六进制）。

use std::sync::LazyLock;

use aes::Aes256;
use base64::Engine;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use regex::Regex;
use serde_json::Value;

use super::{DecodedContent, DecodedFormat, Decryptor};

/// 飞书粘贴保护标签名
const TAG_NAME: &str = "lark-paste-protect";
/// 固定 IV（16 字节）
const IV: &[u8; 16] = b"_larkcustomdata_";
/// AES-256 密钥长度（字节）
const KEY_LEN: usize = 32;

static DATA_CONTENT_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"data-content="([^"]+)""#).expect("invalid data-content regex"));
static WHITESPACE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\s+").expect("invalid whitespace regex"));

type Aes256CbcDec = cbc::Decryptor<Aes256>;

/// 飞书 `lark-paste-protect` 解密器
pub struct LarkPasteProtectDecryptor;

impl Decryptor for LarkPasteProtectDecryptor {
    fn id(&self) -> &'static str {
        "lark"
    }

    fn detect(&self, html: &str) -> bool {
        html.contains(TAG_NAME) && html.contains("data-content")
    }

    fn decrypt(&self, html: &str, key: &str) -> Result<DecodedContent, String> {
        let cipher_bytes = decode_cipher_bytes(html)?;
        let key_bytes = decode_key(key)?;
        let plain = aes256_cbc_decrypt(&cipher_bytes, &key_bytes)?;
        let json: Value =
            serde_json::from_slice(&plain).map_err(|e| format!("解密结果不是合法 JSON: {}", e))?;
        extract_content(&json)
    }
}

/// 从 HTML 中取出 `data-content` 并还原成原始密文字节。
///
/// 没有匹配到 `data-content` 时，把传入内容本身当作 Base64 密文处理，
/// 便于直接解密纯 Base64 字符串。Base64 允许 URL-safe 字符、缺少 padding 与任意空白。
fn decode_cipher_bytes(html: &str) -> Result<Vec<u8>, String> {
    let captured = DATA_CONTENT_RE
        .captures(html)
        .map(|c| c[1].to_string())
        .unwrap_or_else(|| html.trim().to_string());

    let mut b64 = WHITESPACE_RE.replace_all(&captured, "").into_owned();
    // URL-safe -> 标准 Base64
    b64 = b64.replace('-', "+").replace('_', "/");
    // 补 padding
    let pad = b64.len() % 4;
    if pad != 0 {
        b64.push_str(&"=".repeat(4 - pad));
    }

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("data-content 不是合法 Base64: {}", e))?;

    if bytes.is_empty() || bytes.len() % 16 != 0 {
        return Err(format!("密文长度 {} 不是 16 的倍数", bytes.len()));
    }
    Ok(bytes)
}

/// 解析 64 位十六进制密钥（允许前后空白与 `0x` 前缀）
fn decode_key(key: &str) -> Result<Vec<u8>, String> {
    let trimmed = key.trim();
    let hex_str = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
        .unwrap_or(trimmed);
    if hex_str.len() != KEY_LEN * 2 {
        return Err(format!(
            "密钥长度错误：需要 {} 位十六进制字符（AES-256），当前 {} 位",
            KEY_LEN * 2,
            hex_str.len()
        ));
    }
    let bytes =
        hex::decode(hex_str).map_err(|e| format!("密钥不是合法十六进制: {}", e))?;
    if bytes.len() != KEY_LEN {
        return Err("密钥长度错误：需要 32 字节（AES-256）".to_string());
    }
    Ok(bytes)
}

/// AES-256-CBC 解密并去除 PKCS7 填充
fn aes256_cbc_decrypt(cipher_bytes: &[u8], key: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = cipher_bytes.to_vec();
    let cipher = Aes256CbcDec::new_from_slices(key, IV)
        .map_err(|e| format!("AES-CBC 初始化失败: {:?}", e))?;
    let plain = cipher
        .decrypt_padded_mut::<Pkcs7>(&mut buf)
        .map_err(|e| format!("AES-CBC 解密失败（密钥不匹配或数据损坏）: {:?}", e))?;
    Ok(plain.to_vec())
}

/// 按 `text/plain` → `text/html` → `docx/text` 的优先级提取可读内容
fn extract_content(obj: &Value) -> Result<DecodedContent, String> {
    let content = obj
        .get("content")
        .ok_or_else(|| "解密结果缺少 content 字段".to_string())?;

    // 1. 优先 text/plain
    if let Some(text) = content.get("text/plain").and_then(|v| v.as_str()) {
        if !text.is_empty() {
            return Ok(DecodedContent {
                format: DecodedFormat::Plain,
                content: text.to_string(),
            });
        }
    }

    // 2. 其次 text/html（存为 HTML 条目，预览与渲染沿用现有 HTML 路径）
    if let Some(html) = content.get("text/html").and_then(|v| v.as_str()) {
        if !html.is_empty() {
            return Ok(DecodedContent {
                format: DecodedFormat::Html,
                content: html.to_string(),
            });
        }
    }

    // 3. 飞书文档：docx/text 里是 recordMap（可能是 JSON 字符串，也可能已是对象）
    if let Some(docx) = content.get("docx/text") {
        let text = extract_docx_text(docx)?;
        if !text.is_empty() {
            return Ok(DecodedContent {
                format: DecodedFormat::Plain,
                content: text,
            });
        }
    }

    Err("解密结果中没有可识别的文本内容".to_string())
}

/// 从 `docx/text` 的 recordMap 中提取纯文本：
/// 每个记录取 `snapshot.text.initialAttributedTexts.text`，
/// 其中 key 是序号（按数值排序，而非字典序），非空片段以换行连接。
fn extract_docx_text(docx: &Value) -> Result<String, String> {
    let parsed;
    let docx = match docx {
        // 字符串形式：尝试按 JSON 解析，解析失败说明本身就是纯文本，直接返回
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(v) => {
                parsed = v;
                &parsed
            }
            Err(_) => return Ok(s.clone()),
        },
        other => other,
    };

    let record_map = match docx.get("recordMap").and_then(|v| v.as_object()) {
        Some(map) => map,
        None => return Ok(String::new()),
    };

    let mut texts: Vec<String> = Vec::new();
    for item in record_map.values() {
        let Some(text_map) = item
            .pointer("/snapshot/text/initialAttributedTexts/text")
            .and_then(|v| v.as_object())
        else {
            continue;
        };

        // 片段序号按数值排序：字典序下 "10" 会排在 "2" 前面
        let mut entries: Vec<(i64, &String, &Value)> = text_map
            .iter()
            .map(|(k, v)| (k.parse::<i64>().unwrap_or(i64::MAX), k, v))
            .collect();
        entries.sort_by_key(|(n, _, _)| *n);

        for (_, _, value) in entries {
            if let Some(s) = value.as_str() {
                if !s.is_empty() {
                    texts.push(s.to_string());
                }
            }
        }
    }

    Ok(texts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decryptors::{apply_settings, try_decrypt};
    use cbc::cipher::BlockEncryptMut;
    use serde_json::json;

    type Aes256CbcEnc = cbc::Encryptor<Aes256>;

    const KEY_HEX: &str = "44a419c94c53886c7f451e63131fcb5da21b50dbd8eebe6b495030f74fd746e4";

    fn encrypt(plain: &str, key_hex: &str) -> Vec<u8> {
        let key = hex::decode(key_hex).unwrap();
        let mut buf = vec![0u8; plain.len() + 16];
        buf[..plain.len()].copy_from_slice(plain.as_bytes());
        let cipher = Aes256CbcEnc::new_from_slices(&key, IV).unwrap();
        let ct = cipher
            .encrypt_padded_mut::<Pkcs7>(&mut buf, plain.len())
            .unwrap();
        ct.to_vec()
    }

    fn make_html(json: &Value, key_hex: &str) -> String {
        let ct = encrypt(&json.to_string(), key_hex);
        let b64 = base64::engine::general_purpose::STANDARD.encode(ct);
        format!(
            r#"<html><body><lark-paste-protect data-content="{}"></lark-paste-protect></body></html>"#,
            b64
        )
    }

    fn decrypt(html: &str) -> Result<DecodedContent, String> {
        LarkPasteProtectDecryptor.decrypt(html, KEY_HEX)
    }

    #[test]
    fn detect_only_matches_lark_paste_protect() {
        let d = LarkPasteProtectDecryptor;
        assert!(d.detect(r#"<lark-paste-protect data-content="abc"></lark-paste-protect>"#));
        assert!(!d.detect("<html><body><p>hello</p></body></html>"));
        // 只有标签名没有密文属性，不算
        assert!(!d.detect("<lark-paste-protect></lark-paste-protect>"));
        // data-content 出现在普通 HTML 里但没有飞书标签，不算
        assert!(!d.detect(r#"<div data-content="abc"></div>"#));
    }

    #[test]
    fn decodes_text_plain() {
        let json = json!({
            "content": { "text/plain": "你好，世界\n第二行" },
            "key": "some-key"
        });
        let decoded = decrypt(&make_html(&json, KEY_HEX)).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Plain);
        assert_eq!(decoded.content, "你好，世界\n第二行");
    }

    #[test]
    fn decodes_text_html_as_html() {
        let json = json!({
            "content": { "text/html": "<p><b>加粗</b> 正文</p>" }
        });
        let decoded = decrypt(&make_html(&json, KEY_HEX)).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Html);
        assert_eq!(decoded.content, "<p><b>加粗</b> 正文</p>");
    }

    #[test]
    fn prefers_text_plain_over_html() {
        let json = json!({
            "content": {
                "text/plain": "纯文本优先",
                "text/html": "<p>HTML 次之</p>"
            }
        });
        let decoded = decrypt(&make_html(&json, KEY_HEX)).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Plain);
        assert_eq!(decoded.content, "纯文本优先");
    }

    #[test]
    fn decodes_docx_text_from_json_string_with_numeric_key_order() {
        // docx/text 为 JSON 字符串；key 故意用字典序会排错的 "0" / "2" / "10"
        let docx = json!({
            "recordMap": {
                "rec1": {
                    "snapshot": {
                        "text": {
                            "initialAttributedTexts": {
                                "text": { "10": "第三段", "2": "第二段", "0": "第一段", "3": "" }
                            }
                        }
                    }
                },
                "rec2": {
                    "snapshot": {
                        "text": {
                            "initialAttributedTexts": {
                                "text": { "0": "另一条记录" }
                            }
                        }
                    }
                }
            }
        });
        let json = json!({ "content": { "docx/text": docx.to_string() } });
        let decoded = decrypt(&make_html(&json, KEY_HEX)).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Plain);
        assert_eq!(decoded.content, "第一段\n第二段\n第三段\n另一条记录");
    }

    #[test]
    fn decodes_docx_text_from_object() {
        let json = json!({
            "content": {
                "docx/text": {
                    "recordMap": {
                        "rec1": {
                            "snapshot": {
                                "text": {
                                    "initialAttributedTexts": {
                                        "text": { "0": "只有一段" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });
        let decoded = decrypt(&make_html(&json, KEY_HEX)).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Plain);
        assert_eq!(decoded.content, "只有一段");
    }

    #[test]
    fn accepts_url_safe_base64_without_padding_and_with_whitespace() {
        let json = json!({ "content": { "text/plain": "边界字符 >>> ??? 测试" } });
        let ct = encrypt(&json.to_string(), KEY_HEX);
        // 用标准 Base64 生成后转成 URL-safe、去掉 padding、插入空白
        let std_b64 = base64::engine::general_purpose::STANDARD.encode(ct);
        let mut url_safe = std_b64
            .replace('+', "-")
            .replace('/', "_")
            .replace('=', "");
        url_safe.insert_str(0, "\n  ");
        let html = format!(
            r#"<lark-paste-protect data-content="{}"></lark-paste-protect>"#,
            url_safe
        );
        let decoded = decrypt(&html).unwrap();
        assert_eq!(decoded.content, "边界字符 >>> ??? 测试");
    }

    #[test]
    fn accepts_raw_base64_without_html_wrapper() {
        let json = json!({ "content": { "text/plain": "裸密文" } });
        let ct = encrypt(&json.to_string(), KEY_HEX);
        let raw = base64::engine::general_purpose::STANDARD.encode(ct);
        let decoded = decrypt(&raw).unwrap();
        assert_eq!(decoded.content, "裸密文");
    }

    #[test]
    fn rejects_invalid_key_and_wrong_key() {
        let json = json!({ "content": { "text/plain": "x" } });
        let html = make_html(&json, KEY_HEX);

        // 长度不对
        assert!(LarkPasteProtectDecryptor.decrypt(&html, "abcd").is_err());
        // 非十六进制
        assert!(LarkPasteProtectDecryptor
            .decrypt(&html, &"z".repeat(64))
            .is_err());
        // 合法长度但不是同一把钥匙：要么去填充失败，要么解出乱码不是合法 JSON
        let wrong_key = "00".repeat(32);
        assert!(LarkPasteProtectDecryptor.decrypt(&html, &wrong_key).is_err());
    }

    #[test]
    fn accepts_0x_prefixed_and_padded_key() {
        let json = json!({ "content": { "text/plain": "带前缀的密钥" } });
        let html = make_html(&json, KEY_HEX);
        let key = format!("  0x{}  ", KEY_HEX);
        let decoded = LarkPasteProtectDecryptor.decrypt(&html, &key).unwrap();
        assert_eq!(decoded.content, "带前缀的密钥");
    }

    #[test]
    fn rejects_unknown_payload_shape() {
        let json = json!({ "content": { "other": "unknown" } });
        assert!(decrypt(&make_html(&json, KEY_HEX)).is_err());

        let json = json!({ "nocontent": true });
        assert!(decrypt(&make_html(&json, KEY_HEX)).is_err());
    }

    #[test]
    fn registry_respects_settings_toggle_and_key() {
        let json = json!({ "content": { "text/plain": "来自注册表" } });
        let html = make_html(&json, KEY_HEX);

        // 未启用：不解密
        apply_settings(&json!({ "decryptors": { "enabled": false, "keys": { "lark": KEY_HEX } } }));
        assert!(try_decrypt(&html).is_none());

        // 启用但没有密钥：不解密，原样入库
        apply_settings(&json!({ "decryptors": { "enabled": true, "keys": { "lark": "" } } }));
        assert!(try_decrypt(&html).is_none());

        // 启用 + 密钥正确：还原明文
        apply_settings(&json!({ "decryptors": { "enabled": true, "keys": { "lark": KEY_HEX } } }));
        let decoded = try_decrypt(&html).unwrap();
        assert_eq!(decoded.format, DecodedFormat::Plain);
        assert_eq!(decoded.content, "来自注册表");

        // 普通 HTML 不受影响
        assert!(try_decrypt("<html><body>普通内容</body></html>").is_none());

        // 还原为默认关闭，避免影响其它测试
        apply_settings(&json!({}));
        assert!(try_decrypt(&html).is_none());
    }
}
