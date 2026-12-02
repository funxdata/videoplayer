# 005 低配电脑播放卡顿

- 级别：P1
- 位置：`plugin/src/utils/config.rs`、`plugin/src/utils/ffmpeg.rs`、
  `plugin/src/utils/jobs.rs`、`web/src/videoplay/play.ts`、`web/src/app.ts`
- 状态：已修复（2026-12-02）

## 现象

在 2–4 核 / 4GB 内存 / 机械盘的低配电脑上播放本地 1080p 视频时：

- 起播后画面周期性卡顿、掉帧，声音正常；
- 后台正在切片/转码时更明显，浏览器主线程也可能卡住；
- 视频源为高码率 H.264（测试素材 `testvideo/2_video.mp4`：1920×1080、
  25 fps、约 16 Mbps）时最容易复现；
- 没有任何错误提示，用户只看到播放器转圈或长时间首帧。

## 根因

1. **默认并发不感知核心数**：`max_jobs` / `ffmpeg_threads` 原为
   `min(2, CPU 核数)`，2 核机器仍会同时跑 2 路切片/转码，把 CPU 打满。
2. **ffmpeg 与浏览器同优先级**：切片/转码子进程以 normal 优先级运行，
   播放期间与浏览器解码线程直接争抢 CPU。
3. **转码不降分辨率**：`transcode:true` 只转 H.264/AAC，仍保持 1080p；
   低配机器的解码器/MSE 处理 16 Mbps 分片仍然掉帧。
4. **前端固定 500 ms 轮询**：每次 `task` 调用都走 cyctron 主线程同步 FFI，
   低配机上会进一步挤压渲染；同时播放器没有 `waiting`/`stalled`/`error`
   的可见提示，卡顿无法定位。

## 修复（2026-12-02）

- `Config`：2 核及以下默认 `max_jobs=1`、`ffmpeg_threads=1`；4 核及以上保持 2。
- `ffmpeg::slice_command`：本地切片/转码子进程在 Windows 上使用
  `BELOW_NORMAL_PRIORITY_CLASS`，低于浏览器优先级；推流/拉流保持 normal。
- 新增 `max_height` 参数（`play` / `prepare`）：转码时把源缩到指定高度，
  且只在源高度大于上限时缩放，避免放大低分辨率源；缓存键包含该参数。
- 新增 `VIDEOPLAY_TRANSCODE_MAX_HEIGHT` 环境变量作为默认上限（`0` 不限制）。
- 前端 `isLowEndDevice()`：4 核且 4GB 及以下默认勾选“低配模式（720p）”，
  也可用 `?lowend=1` / `?lowend=0` 覆盖；播放时 `transcode=true` +
  `max_height=720`。
- 前端任务轮询从固定 500 ms 逐步退避到 1.5 s；新增 `waiting` / `stalled` /
  `error` 事件提示。
- health 增加 `config.cpu_cores` 与 `config.transcode_max_height`，便于排障。

## 验证

- `cargo test --release`：42 项通过，新增低核默认值、缩放参数、`max_height`
  校验测试。
- `deno check web/src/app.ts`：通过。
- 本地实测（8 核 Windows，插件 0.1.5）：
  - 全片 `-c copy` 切片 1.05 s，17 个分片，共 204 MB；
  - `transcode:true, max_height:720` 切片 18.68 s，ffprobe 确认分片为
    1280×720 H.264；
  - 两种模式的 `cache_key` 不同（`e2c0fc2e8b88fd34` vs `aa8a64a9fc3046ce`），
    不会互相覆盖。

## 遗留

- 切片缓存尚无 TTL/容量上限，小容量磁盘长期使用可能写满（roadmap M4）。
- HLS 分片固定 6 s；低配机器需要更小首屏时可后续做成配置项。
- 带 `-token` 部署时，m3u8 的相对分片请求不会继承 query token；若 cyctron
  对静态资源也校验 token，需要改用 cookie 或 `xhrSetup`。
