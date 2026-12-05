# 核心需求

> 状态：M1 控制面、M2 本地切片、M3 RTMP 推流接收（ffmpeg 单路）已实现。
> 变更本文件时同步更新 [plugin-api.md](./plugin-api.md)、[architecture.md](./architecture.md)、[streaming.md](./streaming.md)。

## 1. 背景

`videoplayer` 是一个本地运行的视频播放器，由两部分组成：

- `web/`：Video.js 8 页面，负责播放器 UI、任务进度和推流地址展示；
- `plugin/`：Rust 动态库 `videoplay_plugin`，由 cyctron 通过 libffi 调用。

播放器**不使用 nginx / SRS**。媒体处理由插件管理 ffmpeg 子进程完成，HLS 产物写入 cyctron 的静态根目录（`web/`），再由 cyctron 静态托管。

原有问题与解决方式：

| 问题 | 解决 |
|---|---|
| 单个视频过大，整文件加载导致卡顿 | 本地文件切片为 HLS，按分片加载 |
| 多视频加载慢 | 列表只加载元数据，点击才切片/播放 |
| 视频切换屏闪 | 复用单个 Video.js 实例，仅切换 `src` |
| 自动切割（切片） | `prepare` / `task` 异步任务 |
| 直播/推流输入 | `media_start` 接收 RTMP 推流或拉取 RTSP/RTMP，输出 HLS |

## 2. 目标

- 页面只和 cyctron 通信（同源 `/videoplay_plugin` 与静态资源）；
- 插件负责源解析、校验、切片任务、RTMP/RTSP 媒体会话；
- 媒体文件不经过插件 ABI，只通过 cyctron 静态路由传输；
- 不引入 nginx/SRS 等外部媒体服务器；
- 借鉴 nginx-rtmp-module 与 xiu 的 HLS 切片/播放列表策略。

**核心闭环**：`web → cyctron → videoplay_plugin → ffmpeg → HLS 文件 → cyctron → Video.js`。

## 3. 非目标

- DRM / 版权保护；
- 公网多租户、鉴权体系（本地进程，默认仅监听本机）；
- 多路 RTMP 并发接收（当前 ffmpeg `-listen 1` 单连接）；
- HTTP-FLV / WebRTC 低延迟输出；
- 视频编辑、转码参数可视化编排；
- 移动端原生播放器。

## 4. 用户故事

| 编号 | 故事 | 验收要点 |
|---|---|---|
| US-1 | 打开页面就能播放指定视频 | `?src=` 或输入框 |
| US-2 | 多个视频间切换不黑屏/闪烁 | 复用播放器实例，仅切换 src |
| US-3 | 本地大文件快速起播 | 后台切片 HLS，进度可见 |
| US-4 | 源地址错误时看到明确提示 | 展示插件返回的 `error` / `message` |
| US-5 | 用 curl 验证插件 | `health` 返回能力与接口清单 |
| US-6 | 用 OBS 推 RTMP，页面播放 | `media_start` 返回推流地址，`hls_ready` 后播放 |

## 5. 功能需求

### FR-1 插件健康检查

- `health` 返回插件名、版本、ABI、接口清单、能力开关、ffmpeg/静态根/RTMP 配置；
- 不依赖外部进程，始终可用；
- `capabilities.local_file_slicing` / `rtmp_ingest` / `rtsp_pull` 反映 ffmpeg 是否可用。

### FR-2 播放描述

输入：

```json
{ "src": "https://example.com/a.m3u8", "poster": "https://example.com/a.jpg" }
```

输出（远程/站内）：

```json
{
  "ok": true,
  "data": {
    "src": "https://example.com/a.m3u8",
    "url": "https://example.com/a.m3u8",
    "mime": "application/x-mpegURL",
    "kind": "hls",
    "player": "videojs",
    "state": "ready"
  }
}
```

- `kind`：`hls` / `mp4` / `webm` / `ogg` / `flv` / `ts` / `unknown`；
- 显式 `mime` 覆盖推断；
- 空 `src` → `missing_src`。

### FR-3 源分类

| 形态 | 示例 | 处理 |
|---|---|---|
| 远程/流地址 | `https://…`、`rtmp://…`、`rtsp://…` | 原样返回；浏览器不能直放的协议走 `media_start` |
| 站内相对路径 | `assets/demo.mp4` | 规范为 `/assets/demo.mp4`，拒绝 `..` |
| 本地绝对文件 | `file:///D:/v/a.mp4`、`D:\v\a.mp4` | 校验存在；命中缓存或创建切片任务 |
| 空串 | — | `missing_src` |

### FR-4 本地文件切片

- 对本地文件调用 ffmpeg 生成 HLS（m3u8 + ts）到 `<web_root>/media/<key>/`；
- 切片必须异步：cyctron 的 libary 调用是同步主线程调用，禁止在插件内阻塞等待转码；
- 任务模型：`prepare` 创建任务 → `task` 查询进度 → 完成后 `play` 返回 HLS URL；
- 缓存键为「规范路径 + 大小 + mtime」，已完成直接命中；
- 默认 `-c copy`；`transcode:true` 时转 H.264/AAC，可用 `max_height` 限制输出高度
  （低配机器播放 1080p 高码率掉帧时转 720p/480p）；
- `stop` 可取消任务。

### FR-5 前端播放器

- 页面加载后创建**一个** Video.js 实例；
- `play(src)` 仅调用 `player.src()`，禁止重建 `<video>` 或重新初始化 player；
- 提供 `play` / `dispose` 最小封装，切换源时不重建 DOM；
- 播放器尺寸自适应容器（`fluid`），保留 `controls`、`playsinline`；
- 本地文件 `state=preparing` 时显示切片进度，完成后自动播放；
- 播放缓冲/停滞/错误时在提示区给出可见状态；
- 检测到 4 核/4GB 及以下设备时默认启用“低配模式（720p）”，转码后播放；
  URL 可用 `?lowend=1` / `?lowend=0` 强制开关。

### FR-6 多视频列表

- 列表只展示元数据，不预加载媒体；
- 点击某个视频才调用 `play`，上一个播放器实例复用；
- 当前 UI 以输入框/URL 为主，列表能力预留。

### FR-7 错误处理

- 业务失败统一返回 `{"ok": false, "error": "<code>", "message": "<可读文案>"}`；
- 前端将 `message` 展示到播放器上方提示区，不吞掉错误；
- 非 JSON / 非 200 响应也要有兜底提示；
- 切片/推流失败时把 ffmpeg 日志尾部带回 `message`。

### FR-8 配置

- cyctron 基址默认为同源；允许 `globalThis.CYCTRON_BASE` 覆盖；
- 默认播放源可由 `?src=` 指定；
- 插件不读取 web 目录的绝对路径，只做 URL 规范化；
- 静态根、ffmpeg、RTMP 监听可通过环境变量覆盖（见 [plugin-api.md §11](./plugin-api.md#11-运行配置)）。

### FR-9 RTMP 推流接收

- `media_start` 以 `mode:"push"` 启动 ffmpeg `-listen 1`，返回 `rtmp_url` 与 `hls_url`；
- 推流端（OBS 等）使用 `rtmp_url`；
- HLS 写入 `<web_root>/live/<app>/<stream>/`；
- `media_status` 返回 `state` 与 `hls_ready`；
- `media_stop` 停止会话；
- 同一端口只允许一路推流（`port_in_use`）；
- 名称只允许字母、数字、`_`、`-`。

### FR-10 RTSP/RTMP 拉流

- `media_start` 以 `mode:"pull"` + `src` 启动；
- RTSP 默认 `-rtsp_transport tcp`；
- 输出 HLS 到 `web/live/<app>/<stream>/`。

## 6. 非功能需求

| 编号 | 要求 | 说明 |
|---|---|---|
| NFR-1 | 响应快 | 非媒体接口 P95 < 50 ms；插件内不做网络/磁盘长等待 |
| NFR-2 | 不阻塞宿主 | 单次调用遵守 cyctron 主线程同步约束，长任务必须任务化 |
| NFR-3 | 输出上限 | 单次响应 ≤ 1 MiB（cyctron 1.0.22+；1.0.21 为 64 KiB）；媒体不走 ABI |
| NFR-4 | 跨平台 | Windows x64 / Linux x64 / Linux arm64 / macOS universal2，架构与 cyctron 一致 |
| NFR-5 | 路径安全 | 站内路径拒绝 `..`；流名/应用名白名单 |
| NFR-6 | 可观测 | 统一信封，含 `interface`；ffmpeg 日志落盘 |
| NFR-7 | 可测试 | 接口可用 curl 验证；核心逻辑有 Rust 单元测试 |

## 7. 验收标准

- [x] `health` 返回 `ok:true`，接口清单含 `health` / `play` / `prepare` / `task` / `stop` / `media_*` / `info`。
- [x] `play` 对远程 HLS/MP4 URL 返回正确的 `url` / `mime` / `kind`。
- [x] `play` 对站内相对路径返回以 `/` 开头的 URL，拒绝 `..`。
- [x] `play` 对不存在的本地文件返回 `file_not_found`，不崩溃。
- [x] 本地文件首次播放返回 `state=preparing`，切片完成后返回 `/media/<key>/index.m3u8`。
- [x] `media_start` 返回 RTMP 推流地址；推流后 `hls_ready=true`。
- [x] 页面用 `?src=<HLS URL>` 能播放；切换两次源不出现整页闪烁。
- [x] 低配机器可勾选“低配模式（720p）”；2 核及以下默认串行切片；
      本地切片/转码在 Windows 下使用 `BELOW_NORMAL_PRIORITY_CLASS`，Linux/macOS
      使用 `nice -n 10`，以低于浏览器的优先级运行。
- [x] `cargo test --manifest-path plugin/Cargo.toml` 通过。
- [x] `deno check web/src/app.ts` 通过。

## 8. 约束与风险

| 项 | 约束/风险 | 应对 |
|---|---|---|
| cyctron 调用模型 | 同步、主线程；句柄缓存，覆盖 DLL 需重启 | 接口保持短小；文档注明重启 |
| ffmpeg | 外部可执行文件，平台包不一致 | 随包携带；启动时探测，缺失返回明确错误 |
| RTMP 推流 | ffmpeg `-listen 1` 单连接、单路 | 多路需多端口或后续嵌入 xiu `rtmp` |
| 编码兼容 | 浏览器仅支持 H.264/AAC 等 | 本地文件 `transcode:true`；推流端改编码 |
| HLS 延迟 | 切片 + 播放列表带来秒级延迟 | 点播可接受；直播低延迟后续评估 HTTP-FLV/WebRTC |
| 磁盘占用 | 切片/直播产物增长 | 后续增加 LRU/过期清理 |
