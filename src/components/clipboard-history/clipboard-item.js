// --- 工具函数：防止 XSS 攻击 ---
import { t } from "../../utils/i18n.js";
import { normalizeImagePreviewSize } from "../../services/theme-service.js";
const escapeHtml = (str) => {
  if (str === null || str === undefined) return "";
  const map = {
    "&": "&amp;",
    "<": "&lt;",
    ">": "&gt;",
    '"': "&quot;",
    "'": "&#039;",
  };
  return String(str).replace(/[&<>'"]/g, (m) => map[m]);
};

// --- 图标资源 (保持不变，SVG 很通用) ---
const ICONS = {
  edit: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7"></path><path d="M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z"></path></svg>`,
  copy: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>`,
  delete: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>`,
  favorite: `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z"></path></svg>`,
  favoriteFilled: `<svg viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20.84 4.61a5.5 5.5 0 0 0-7.78 0L12 5.67l-1.06-1.06a5.5 5.5 0 0 0-7.78 7.78l1.06 1.06L12 21.23l7.78-7.78 1.06-1.06a5.5 5.5 0 0 0 0-7.78z"></path></svg>`,
};

// --- 模块级缓存：图片预览大小设置（百分比，0 表示不显示缩略图）---
let _cachedImagePreviewSize = null;

function getImagePreviewSize() {
  if (_cachedImagePreviewSize !== null) {
    return _cachedImagePreviewSize;
  }
  try {
    const saved = localStorage.getItem('snipjet-settings');
    const settings = saved ? JSON.parse(saved) : null;
    _cachedImagePreviewSize = normalizeImagePreviewSize(
      settings?.interface?.image_preview_size
    );
  } catch (e) {
    _cachedImagePreviewSize = normalizeImagePreviewSize(undefined);
  }
  return _cachedImagePreviewSize;
}

export function clearImagePreviewSizeCache() {
  _cachedImagePreviewSize = null;
}

/**
 * 渲染单个剪贴板项目
 * @param {Object} item - 解析后的剪贴板项目
 * @param {Object} [options] - 渲染上下文
 * @param {boolean} [options.latest] - 是否为最新一条（使用最新条目的预览行数）
 * @returns {string} - 渲染后的HTML字符串
 */
export function renderClipboardItem(item, options = {}) {
  if (!item) {
    console.warn("[renderClipboardItem] item 为空");
    return "";
  }

  const { latest = false } = options;

  const uniqueId =
    item.id ||
    (typeof crypto !== "undefined" && crypto.randomUUID
      ? crypto.randomUUID()
      : `temp-${Math.random().toString(36).slice(2)}`);
  const elementId = `item-${uniqueId}`;

  // 条目时间：今天只显示 HH:MM，更早的补上日期
  const formatItemTime = (timestamp) => {
    if (!timestamp) return "";
    const date = new Date(timestamp);
    const now = new Date();
    const time = date.toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
    });
    if (date.toDateString() === now.toDateString()) {
      return time;
    }
    return `${date.getMonth() + 1}/${date.getDate()} ${time}`;
  };

  const safeData = {
    // 不再在 DOM 上存完整内容；交互时通过 id 调 get_clipboard_content 懒加载。
    // format 是内部枚举值 (html/plain/rtf)，只包含字母，无需转义
    // 转义会破坏 === "html" 的判断
    format: item.format || "plain",
    timestamp: item.encodedTimestamp,
    preview: escapeHtml((item.preview || "").trim()),
    // 图片格式统一显示 IMG
    label: escapeHtml(item.format === "image" ? "IMG" : item.formatLabel),
    // 有字数才显示
    wordCount: item.wordCount ? t('item.charCount').replace("{n}", item.wordCount) : "",
    itemTime: escapeHtml(formatItemTime(item.timestamp)),
    isFavorite: item.isFavorite || false,
  };

  const imagePreviewSize = getImagePreviewSize();

  // 生成预览内容（根据格式类型）
  let previewHtml;
  if (item.format === "image" && item.content) {
    if (imagePreviewSize === 0) {
      // 无预览：只显示元信息占位
      const sizeInfo = item.imageWidth && item.imageHeight
        ? `${item.imageWidth} × ${item.imageHeight}`
        : t('item.unknownSize');
      previewHtml = `<div class="image-placeholder">
        <span class="placeholder-icon">📷</span>
        <span class="placeholder-info">${sizeInfo}</span>
      </div>`;
    } else {
      // 图片预览：使用占位符，异步加载；
      // 尺寸由设置里的百分比决定，高度按同一比例缩放
      previewHtml = `<img src=""
                           data-image-path="${item.content}"
                           alt="${t('item.imageAlt')}"
                           class="preview-image loading"
                           style="max-width: ${imagePreviewSize}%; max-height: ${imagePreviewSize * 2}px"
                           loading="lazy" />`;
    }
  } else {
    // 预览分两层：外层是固定视口（高度 = 可见行数），内层是被滚动的那层文字。
    // 滚动必须发生在视口内部 —— 整个视口一起位移的话，文字会溢出卡片，
    // 卡片底部还会空出一块。
    previewHtml = `<div class="item-preview">
      <div class="preview-track">
        <span class="preview-text">${safeData.preview}</span>
      </div>
    </div>`;
  }

  // 交互属性（所有条目共用）
  // 最新一条不加修饰类（沿用基础预览行数），其余标记为 is-row 以使用历史行数
  const classNames =
    "clipboard-item" +
    (latest ? "" : " is-row") +
    (safeData.isFavorite ? " is-favorite" : "");

  // 点击行为由 clipboard-history 容器上的事件委托处理（见 main.js），
  // 这里只标注动作类名，便于将来启用 CSP 时不再依赖内联事件
  const itemAttrs = `
      class="${classNames}"
      id="${elementId}"
      data-format="${safeData.format}"
      data-timestamp="${safeData.timestamp}"
      data-id="${uniqueId}"
      data-image-width="${item.imageWidth || ''}"
      data-image-height="${item.imageHeight || ''}"
      data-image-size="${item.imageSize || ''}"
      data-image-format="${item.imageFormat || ''}"
      role="button"
      tabindex="0"`;

  const actionsHtml = `
      <div class="item-actions-hotzone">
        <div class="item-actions-overlay">
          <button class="card-btn btn-favorite ${safeData.isFavorite ? 'active' : ''}" title="${safeData.isFavorite ? t('action.unfavorite') : t('action.favorite')}" aria-label="${safeData.isFavorite ? t('action.unfavorite') : t('action.favorite')}">
            ${safeData.isFavorite ? ICONS.favoriteFilled : ICONS.favorite}
          </button>
          <button class="card-btn btn-edit" title="${t('action.edit')}" aria-label="${t('action.edit')}">
            ${ICONS.edit}
          </button>
          ${safeData.format !== "image" ? `<button class="card-btn btn-plain" title="${t('action.pasteAsPlainText')}" aria-label="${t('action.pasteAsPlainText')}">
            ${ICONS.copy}
          </button>` : ""}
          <button class="card-btn btn-delete" title="${t('action.delete')}" aria-label="${t('action.delete')}">
            ${ICONS.delete}
          </button>
        </div>
      </div>`;

  // 卡片外侧的元信息（均不占卡片高度）：左下角时间，右下角"字数 + 类型"
  const outsideMetaHtml = `
      <span class="item-time">${safeData.itemTime}</span>
      <span class="item-meta">${[safeData.wordCount, safeData.label].filter(Boolean).join(" ")}</span>`;

  return `
    <div ${itemAttrs}
    >
${actionsHtml}

      <div class="item-body">
        ${previewHtml}
      </div>

${outsideMetaHtml}
    </div>
  `;
}

// Frontend image cache
const imageCache = new Map();

/**
 * 异步加载图片元素
 * @param {HTMLImageElement} imgElement - 图片元素
 */
export async function loadItemImage(imgElement) {
  const relativePath = imgElement.dataset.imagePath;
  if (!relativePath) return;

  // Skip if already loaded
  if (!imgElement.classList.contains('loading')) return;

  // Check cache first
  if (imageCache.has(relativePath)) {
    imgElement.src = imageCache.get(relativePath);
    imgElement.classList.remove('loading');
    return;
  }

  try {
    // 动态导入 Tauri invoke
    const { invoke } = await import('@tauri-apps/api/core');
    const base64 = await invoke('read_image_as_base64', { relativePath });
    const dataUrl = `data:image/png;base64,${base64}`;
    imageCache.set(relativePath, dataUrl);
    imgElement.src = dataUrl;
    imgElement.classList.remove('loading');
  } catch (e) {
    console.error('Failed to load image:', e);
    // 显示占位符文本
    imgElement.replaceWith(document.createTextNode(t('item.imageLoadFailed')));
  }
}

/**
 * 清除图片缓存
 */
export function clearImageCache() {
  imageCache.clear();
}

/**
 * 加载所有图片预览（在列表渲染后调用）
 */
export function loadAllImagePreviews() {
  const images = document.querySelectorAll('.preview-image.loading');
  images.forEach(img => loadItemImage(img));
}
