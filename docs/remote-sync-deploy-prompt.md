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
  "text_expand": [TextExpandRule],
  "deleted": {
    "history": { "<id>": 1760000000000 },
    "favorites": { "<id>": 1760000000000 },
    "text_expand": { "<key>": 1760000000000 }
  },
  "favorite_times": { "<id>": 1760000000000 }
}
```

- `ClipboardItem` 字段：`id`、`format`（`text` / `html` / `markdown` / `rtf` / `custom:<name>`）、`content`、`preview`、`timestamp`（毫秒）、`word_count`、`metadata`（字符串字典）、`is_favorite`。
- `TextExpandRule` 字段：`key`（触发词）、`content`、`group`、`description`、`date`、`updated_at`（最后新增/修改时间，毫秒）。
- `deleted`：手动删除标记（tombstone），记录被手动删除的条目/收藏/规则的删除时间（毫秒）。
- `favorite_times`：当前有效收藏的收藏时间（毫秒），用于与取消收藏的删除标记比较。
- `image` 与 `files` 类型依赖本机路径，不参与同步。

### 合并规则（远端必须实现）

1. 删除标记取并集：`deleted` 中三类数据同一 key 取较大的删除时间。
2. 剪贴板历史按 `id` 归并；同 `id` 且内容相同、时间戳差 **小于 5000 毫秒** 视为同一次复制，忽略后到者；时间差达到或超过 5 秒时取时间戳较新的一条。
3. 历史删除：若 `deleted.history[id] >= item.timestamp` 则删除该条；若 `item.timestamp` 更新（删除后又重新复制）则保留并清除该删除标记。
4. 收藏按 `id` 取并集（`favorite_times` 同一 id 取较大值）。收藏时间 `favorite_times[id]`（缺失时取 `item.timestamp`）`<= deleted.favorites[id]` 则视为已取消收藏并丢弃；否则保留并清除该删除标记。
5. 文本扩展按 `key` 合并，同 `key` 内容冲突时按 `(updated_at, date, content, group, description)` 字典序取较大者。若 `deleted.text_expand[key] >= rule.updated_at` 则删除该规则；若规则 `updated_at` 更新（删除后重新添加/修改）则保留并清除该删除标记。
6. 历史合并后按 `timestamp` 倒序排序；历史保留上限由 `remote_max_items` 控制（截断到最新 N 条），收藏与文本扩展不截断。
7. 失效的删除标记（被更新的有效数据覆盖）应从结果中移除；`favorite_times` 只保留仍有效的收藏。
8. `/api/sync` 必须先把客户端提交的数据与远端已有数据合并、把删除标记持久化，再返回**合并后的完整载荷**。

## 二、部署方式

### 方式 A：便携版常驻（最简单，适合 Windows 主机 / 内网 PC）

1. 从 Release 下载 `SnipJet_<version>_x64-portable.zip` 并解压到固定目录。
2. 启动 `SnipJet.exe`，打开 **设置 → 存储 → 多端同步**。
3. 打开「启用多端同步」与「本机监听服务端」，设置「本机监听端口」（默认 `3210`，填 `0` 等同不启动本机服务），按需调整「远端最多保存条数」。
4. 保存后在浏览器访问 `http://<主机IP>:3210/` 确认面板可打开，或在设置里点「测试连接」验证。
5. 其他设备在各自设置里填写「远程地址 = 主机IP」「远程端口 = 3210」，选择按时间或按复制次数同步即可；作为纯客户端连接独立服务端时，关闭「本机监听服务端」避免端口冲突。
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
- 载荷结构：{ "history": ClipboardItem[], "favorites": ClipboardItem[], "text_expand": Rule[], "deleted": Tombstones, "favorite_times": {id: 毫秒} }。
  ClipboardItem: { id, format, content, preview, timestamp(毫秒), word_count, metadata(对象), is_favorite }
  Rule: { key, content, group, description, date, updated_at(毫秒) }
  Tombstones: { history: {id: 毫秒}, favorites: {id: 毫秒}, text_expand: {key: 毫秒} }
- 合并规则：
  1) deleted 删除标记按类型取并集（同 key 取较大删除时间）；
  2) history 按 id 归并；同 id 且内容相同、时间戳差 < 5000ms 时忽略后到者；否则取时间戳较新者；
  3) 若 deleted.history[id] >= item.timestamp 则删除该历史条目；若 item.timestamp 更新则保留并清除该标记；
  4) favorites 按 id 取并集，favorite_times 同 id 取较大值；收藏时间 <= deleted.favorites[id] 则视为已取消收藏并丢弃，否则保留并清除该标记；
  5) text_expand 按 key 合并，冲突时取 (updated_at, date, content, group, description) 字典序较大者；deleted.text_expand[key] >= rule.updated_at 则删除该规则，否则保留并清除该标记；
  6) history 合并后按 timestamp 倒序并截断到 REMOTE_MAX_ITEMS（环境变量配置，默认 500）；
  7) 合并结果与删除标记都必须持久化（推荐 SQLite 或单个 JSON 文件），并在 POST /api/sync 的响应中返回合并后的完整载荷（失效删除标记需移除）；
  8) 忽略 format 为 image / files 的条目。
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
