# 里程碑与实施计划

## 状态总览

| 里程碑 | 目标 | 状态 |
|---|---|---|
| M0 | 包结构与 dytes 初始化（`web` / `sys`） | ✅ 已完成 |
| M1 | 控制面闭环：cyctron → `videoplay_plugin` → Video.js | ✅ 已完成 |
| M2 | 本地文件自动切片（ffmpeg + 任务接口） | ✅ 已完成 |
| M3 | RTMP 推流接收 / RTSP·RTMP 拉流（ffmpeg → HLS） | ✅ 已完成（单路） |
| M4 | 多路 RTMP、HTTP-FLV/WebRTC、切片清理 | ⏳ 待开始 |

**不使用 nginx / SRS**。媒体处理全部收敛到 `videoplay_plugin` 管理的 ffmpeg 子进程，HLS 由 cyctron 静态托管。

## M0：工程结构

- `web/dytes.json`（type `web`）、`plugin/dytes.json`（type `sys`）；
- 旧根目录结构迁移到 `web/`、`plugin/`；
- 插件 crate 为 `cdylib`。

## M1：控制面闭环

- `post_health` / `post_play` / `post_info` 及 GET 变体；
- JSON 信封、`-1001` 扩容、错误码；
- 源分类与 MIME 推断；
- 单实例 Video.js 播放器，`?src=` 驱动。

## M2：本地切片

### 已交付

1. `plugin/src/config.rs`：静态根、ffmpeg/ffprobe 探测、RTMP 配置；
2. `plugin/src/source.rs`：源分类、MIME、站内路径安全检查；
3. `plugin/src/ffmpeg.rs`：切片/推流/拉流命令构造、进度解析；
4. `plugin/src/jobs.rs`：
   - `Task` 注册表与后台线程；
   - 缓存键（路径 + 大小 + mtime）；
   - `prepare` / `task` / `stop`；
   - ffmpeg 日志落盘，失败时回传日志尾部；
5. `play` 对本地文件自动创建切片任务，返回 `state=preparing`；
6. 前端轮询任务进度并在完成后自动播放。

### 产物

```
web/media/<cache_key>/
├── index.m3u8
├── seg-00000.ts
└── ffmpeg.log
```

## M3：RTMP / RTSP 输入

### 已交付

- `media_start`（`mode:"push"`）：ffmpeg `-listen 1` 接收单路 RTMP 推流，写 HLS；
- `media_start`（`mode:"pull"`）：拉取 RTSP/RTMP/HTTP 源，写 HLS；
- `media_status` / `media_stop` / `media_list`；
- 直播 HLS 参数参考 nginx-rtmp-module：`-hls_time 2`、`-hls_list_size 6`、`delete_segments`、`omit_endlist`、`append_list`；
- 前端推流面板：显示 `rtmp_url`，轮询 `hls_ready` 后自动播放。

### 限制

- ffmpeg `-listen 1` 只接受一个连接，因此**同一端口只能一路推流**；
- 多路推流需要多个端口，或嵌入 xiu 的 `rtmp` crate；
- 仅输出 HLS，无 HTTP-FLV / WebRTC。

## M4：后续

1. **多路 RTMP**：评估嵌入 xiu `rtmp` + `streamhub`，替换 ffmpeg `-listen 1`；
2. **低延迟**：HTTP-FLV（参考 xiu `httpflv`）或 WebRTC；
3. **切片清理**：LRU/过期删除 `web/media`、`web/live`；
4. **多视频列表**：元数据列表 + 按需切片；
5. **转码策略**：编码探测后自动决定 copy/transcode；0.1.5 已提供
   `max_height` 720p 低配模式与低核默认串行，自动探测仍待做；
6. **打包**：✅ 已拆出独立 `ffmpeg_sidecar` sys 包，windows / linux / arm / macos 四平台产物由 CI 固定版本下载并校验。

## M5：ffmpeg 分发（已实施）

- `ffmpeg_sidecar/`：sys 包，按 `windows` / `linux` / `arm` / `macos` 导出
  `ffmpeg`、`ffprobe` 与许可证（`arm` 为 Linux ARM64，dytes ≥ 0.2.33）；
- `videoplay_plugin` 的 `dytes.json` 增加 `dependencies-sys.ffmpeg_sidecar`，
  消费方只执行 `dytes install sys videoplay_plugin` 即可获得完整运行环境；
- `scripts/fetch_ffmpeg_sidecar.py`：固定 release + SHA-256 校验，
  macOS 用 `lipo` 合并 arm64/x86_64；
- 插件侧补 `libary/` 查找、Unix `0755` 与 health `missing` 诊断。

详见 [usage.md §1.1](./usage.md) 与 [ffmpeg_sidecar/NOTICE.md](../ffmpeg_sidecar/NOTICE.md)。

## 验证

```bash
# Rust 单元测试
cargo test --manifest-path plugin/Cargo.toml

# 构建
cargo build --release --manifest-path plugin/Cargo.toml

# 前端类型
cd web && deno check src/app.ts
```

接口验证见 [docs/README.md](./README.md#快速验证)。

## 待决问题

| 问题 | 选项 | 建议 |
|---|---|---|
| 多路 RTMP 由谁实现 | 多端口 ffmpeg / 嵌入 xiu `rtmp` | 先多端口，长期嵌 xiu |
| 切片清理策略 | LRU / TTL / 手动 | TTL + 容量上限 |
| 低延迟协议 | HTTP-FLV / WebRTC | 先 HTTP-FLV |
| ffmpeg 分发 | 独立 sys 包 / 并入插件 / 运行时下载 / 系统依赖 | 独立 `ffmpeg_sidecar` sys 包（已实施） |
| 转码默认值 | 始终 copy / 自动探测 | copy 优先，失败提示 transcode |
