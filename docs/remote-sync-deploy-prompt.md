# SnipJet 独立远端同步服务端 · 部署教程 / 提示词

> 本文件是 SnipJet 多端同步的「远端部署方式」说明，同时是一份可直接复制给 AI 编码代理执行的提示词。
> 它会被同步服务打包进 `/api/data` 的 `info.deploy_prompt` 字段，随 Release 一并发布。

## 一、这份东西是干什么的

SnipJet 的多端同步采用「客户端推送 → 远端合并 → 拉回本地再合并」的模式。远端只需要提供三个 HTTP 接口：

| 方法 | 路径 | 说明 |
| --- | --- | --- |
| `GET` | `/` | 返回简单的 HTML 面板，查看剪贴板历史、收藏、文本扩展规则的值信息 |
| `GET` | `/api/data` | 返回 JSON：`history`、`favorites`、`text_expand`、`info`、`server_time` |
| `POST` | `/api/sync` | 请求体与响应体均为合并载荷 JSON |

### 同步载荷格式

```json
{
  "history": [ClipboardItem],
  "favorites": [ClipboardItem],
  "text_expand": [TextExpandRule]
}
```

- `ClipboardItem` 字段：`id`、`format`（`text` / `html` / `markdown` / `rtf` / `custom:<name>`）、`content`、`preview`、`timestamp`（毫秒）、`word_count`、`metadata`（字符串字典）、`is_favorite`。
- `TextExpandRule` 字段：`key`（触发词）、`content`、`group`、`description`、`date`。
- `image` 与 `files` 类型依赖本机路径，不参与同步。

### 合并规则（远端必须实现）

1. 剪贴板历史按 `id` 归并；同 `id` 且内容相同、时间戳差 **小于 5000 毫秒** 视为同一次复制，忽略后到者；时间差达到或超过 5 秒时取时间戳较新的一条。
2. 合并后按 `timestamp` 倒序排序。
3. 历史保留上限由 `remote_max_items` 控制（截断到最新 N 条）；收藏与文本扩展不截断。
4. 收藏按 `id` 合并取并集；文本扩展按 `key` 合并，同 `key` 内容冲突时按 `(date, content, group, description)` 字典序取较大者，保证多端收敛一致。
5. `/api/sync` 必须先把客户端提交的数据与远端已有数据合并、持久化，再返回**合并后的完整载荷**。

## 二、部署方式

### 方式 A：便携版常驻（最简单，适合 Windows 主机 / 内网 PC）

1. 从 Release 下载 `SnipJet_<version>_x64-portable.zip` 并解压到固定目录。
2. 启动 `SnipJet.exe`，打开 **设置 → 存储 → 多端同步**。
3. 打开「启用多端同步」，设置「本机监听端口」（默认 `3210`），按需调整「远端最多保存条数」。
4. 保存后在浏览器访问 `http://<主机IP>:3210/` 确认面板可打开。
5. 其他设备在各自设置里填写「远程地址 = 主机IP」「远程端口 = 3210」，选择按时间或按复制次数同步即可。
6. 建议在主机防火墙放行该端口，且仅在可信内网 / Tailscale / WireGuard 内暴露。

### 方式 B：独立常驻服务端（Linux 服务器 / NAS / 容器）

可将以下提示词交给具备仓库访问权限的 AI 编码代理，也可据此手工实现一个只做同步的轻量服务：

```text
你是一名后端工程师，请在目标主机上为 SnipJet 部署一个「独立远端同步服务端」。

背景与协议：
- 服务只需提供 3 个 HTTP 接口：
  GET  /          返回一个简单的 HTML 面板，展示 history / favorites / text_expand 的值信息；
  GET  /api/data  返回 JSON：{ history, favorites, text_expand, info, server_time }；
  POST /api/sync  接收客户端上传的合并载荷并返回合并后的完整载荷。
- 载荷结构：{ "history": ClipboardItem[], "favorites": ClipboardItem[], "text_expand": Rule[] }。
  ClipboardItem: { id, format, content, preview, timestamp(毫秒), word_count, metadata(对象), is_favorite }
  Rule: { key, content, group, description, date }
- 合并规则：
  1) history 按 id 归并；同 id 且内容相同、时间戳差 < 5000ms 时忽略后到者；否则取时间戳较新者；
  2) history 合并后按 timestamp 倒序并截断到 REMOTE_MAX_ITEMS（环境变量配置，默认 500）；
  3) favorites 按 id 取并集；text_expand 按 key 合并，冲突时取 (date, content, group, description) 字典序较大者；
  4) 合并结果必须持久化（推荐 SQLite 或单个 JSON 文件），并在 POST /api/sync 的响应中返回合并后的完整载荷；
  5) 忽略 format 为 image / files 的条目。
- 参考实现：仓库 src-tauri/src/sync/mod.rs（axum 服务端与合并逻辑），可直接复用其接口与规则。

部署要求：
1. 生成一个可独立启动的服务端程序（推荐 Rust + axum，或 Go/Python 单文件），监听 0.0.0.0:REMOTE_PORT（默认 3210）；
2. 提供持久化数据目录，容器/主机重启后数据不丢；
3. 提供 Dockerfile + docker-compose.yml 或 systemd unit 示例，支持环境变量 REMOTE_PORT、REMOTE_MAX_ITEMS、DATA_DIR；
4. 提供 /healthz 健康检查（可选但推荐）；
5. 服务端默认无鉴权，请给出部署建议：仅监听内网 / Tailscale / VPN，或在前面加带 TLS 与 BasicAuth 的反向代理；
6. 输出启动命令、验证方式（curl 调用 /api/data 与 /api/sync 的示例）、日志与升级/备份说明。
7. 不要修改 SnipJet 桌面端代码；客户端只需把「远程地址/远程端口」指向该服务即可。
```

## 三、验证清单

- `curl http://<IP>:<端口>/` 返回可读面板；
- `curl http://<IP>:<端口>/api/data` 返回包含 `history`、`favorites`、`text_expand`、`info` 的 JSON；
- 在 SnipJet 中点击「立即同步」，两端剪贴板历史、收藏、文本扩展一致；
- 相同内容在 5 秒内重复出现不会产生重复条目。

## 四、安全提示

同步服务默认不携带鉴权，任何能访问端口的设备都可以读写同步数据。请务必只在可信网络中开放，或通过反向代理增加 TLS 与认证，并定期备份远端持久化数据。
