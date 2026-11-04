// 剪贴板历史记录组件
import {parseClipboardItem} from "../../utils/content-parser.js";
import {renderClipboardItem, loadAllImagePreviews} from "./clipboard-item.js";
import { t } from "../../utils/i18n.js";

// 样式由页面统一引入（index.html 的 <link>，构建时并入主样式表），
// 组件内不再自行注入，避免同一份 CSS 被加载两次。

/**
 * 从列表中移除剪贴板项目（通过 DOM 操作）
 * @param {string} id - 项目 ID
 * @returns {boolean} - 是否移除成功
 */
export function removeClipboardItem(id) {
  const element = document.querySelector(`[data-id="${id}"]`);
  if (element) {
    element.remove();
    return true;
  }
  return false;
}

/**
 * 预置新剪贴板项目到列表开头（通过 DOM 操作）
 * @param {object} item - 剪贴板项目
 */
export function prependClipboardItem(item) {
  // DOM 操作模式需要外部调用 renderHistory，这里不做处理
  console.warn("prependClipboardItem: DOM 模式不支持增量添加，需调用 renderHistory");
}

/**
 * 渲染剪贴板历史记录
 * @param {Array} history - 历史记录数据
 * @param {HTMLElement} container - 容器元素
 * @param {HTMLElement} statusElement - 状态元素
 */
export function renderHistory(history, container, statusElement) {
  if (!container) {
    return;
  }

  if (history && history.length > 0) {
    const html = history
      .map((item, index) =>
        // 只有最新一条使用"最新条目预览行数"：列表顶部即默认粘贴目标
        renderClipboardItem(parseClipboardItem(item), { latest: index === 0 }),
      )
      .join("");

    container.innerHTML = html;

    // 异步加载图片预览
    loadAllImagePreviews();

    // 标记被行数上限截断的预览，悬停时缓慢滚动
    markScrollablePreviews(container);

    if (statusElement) {
      statusElement.textContent = "";
    }
  } else {
    container.innerHTML = "";
    if (statusElement) {
      statusElement.textContent = "";
    }
  }
}

/**
 * 标记预览溢出情况，并决定悬停时的滚动方向。
 *
 * 预览框（.item-preview）是固定视口，高度就是可见行数；被滚动的那层
 * 文字（.preview-track）在视口内部位移，所以文字永远滚不出卡片，
 * 卡片里也不会因为位移而空出一块。
 *
 * 方向按可见行数分：
 * - 可见 1 行：文字横向排开不换行，从右往左缓缓移过来（两份内容接续，无缝）
 * - 可见多行：文字纵向缓缓移过去，顶端只停一小会儿，底端留一段停顿
 *
 * 距离和时长都由这里量出来后写进 CSS 变量，滚到末尾刚好接上被裁掉的
 * 那部分，不会滚过头在卡片里留出空白。
 * @param {HTMLElement} container - 列表容器（或单张卡片）
 */
export function markScrollablePreviews(container) {
  if (!container) {
    return;
  }
  container.querySelectorAll(".item-preview").forEach((preview) => {
    const card = preview.closest(".clipboard-item");
    const track = preview.querySelector(".preview-track");
    if (!card || !track) {
      return;
    }
    const text = track.querySelector(".preview-text");
    if (!text) {
      return;
    }

    // 先清掉上一轮的状态：同一批元素可能被重复标记（例如设置变更后重绘），
    // 不清干净会留下多余的克隆和失效的距离
    card.classList.remove("has-overflow", "scroll-vertical", "scroll-horizontal");
    preview.classList.remove("has-marquee");
    track.style.removeProperty("--preview-scroll-distance");
    track.style.removeProperty("--preview-scroll-duration");
    track.querySelectorAll(".preview-text-repeat").forEach((node) => node.remove());

    // 可见行数：1 行走横向，多行走纵向
    const lines =
      parseFloat(getComputedStyle(preview).getPropertyValue("--preview-lines")) || 1;

    if (lines <= 1) {
      markHorizontalScroll(preview, track, text, card);
    } else {
      markVerticalScroll(preview, track, card);
    }
  });
}

/**
 * 单行预览：文字横向铺开，悬停时从右往左缓缓移过来。
 *
 * track 里放两份同样的内容，滚过一份时另一份正好补上，所以中途不会
 * 露出一侧空白；位移正好是一份的宽度，接缝处看不出断点。
 * @param {HTMLElement} preview - 预览视口
 * @param {HTMLElement} track - 被滚动的那层
 * @param {HTMLElement} text - 原始文字
 * @param {HTMLElement} card - 所属卡片
 */
function markHorizontalScroll(preview, track, text, card) {
  // 先让文字横向铺开不换行，宽度才是真实的整行长度
  preview.classList.add("has-marquee");

  const copyWidth = text.getBoundingClientRect().width;
  // 放得下就不用滚
  if (copyWidth <= preview.clientWidth + 1) {
    preview.classList.remove("has-marquee");
    return;
  }

  // 复制一份同样的内容接在后面，供滚动接续
  const repeat = text.cloneNode(true);
  repeat.classList.add("preview-text-repeat");
  repeat.setAttribute("aria-hidden", "true");
  track.appendChild(repeat);

  card.classList.add("has-overflow", "scroll-horizontal");

  // 滚一整份的宽度；内容越长给越久的时间，免得长内容一闪而过
  const seconds = Math.min(Math.max(copyWidth / 60, 8), 45);
  track.style.setProperty("--preview-scroll-duration", `${seconds.toFixed(1)}s`);
}

/**
 * 多行预览：文字纵向缓缓移过去。
 * @param {HTMLElement} preview - 预览视口
 * @param {HTMLElement} track - 被滚动的那层
 * @param {HTMLElement} card - 所属卡片
 */
function markVerticalScroll(preview, track, card) {
  // track.scrollHeight 是完整内容高度，preview.clientHeight 是行数上限裁出来的高度
  const distance = track.scrollHeight - preview.clientHeight;
  if (distance <= 1) {
    return;
  }
  card.classList.add("has-overflow", "scroll-vertical");
  track.style.setProperty("--preview-scroll-distance", `${distance}px`);
  // 滚得越远给越久的时间，免得长内容一闪而过
  const seconds = Math.min(3 + distance / 18, 9);
  track.style.setProperty("--preview-scroll-duration", `${seconds.toFixed(1)}s`);
}

/**
 * 创建模拟数据（用于测试）
 * @returns {Array} - 模拟历史记录
 */
export function createMockHistory() {
  const mockContent = t("item.mockContent");
  return [
    {
      id: "mock-1",
      timestamp: Date.now(),
      hash: "abc123",
      content: mockContent,
      preview: mockContent,
      format: "plain",
      word_count: 8,
    },
  ];
}