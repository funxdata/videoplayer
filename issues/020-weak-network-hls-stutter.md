# 020 弱网下 HLS 播放卡顿：copy 切片码率过高、VHS 串行整片下载

- 级别：P2
- 位置：`plugin/src/utils/ffmpeg.rs`（`slice_command`）、`web/src/videoplay/play.ts`
- 状态：open（0.1.5 提供 720p 低配模式缓解；默认/自动转码、maxrate、多码率待做）

## 现象

宿主项目 `yumen65_screen_web` 使用 0.1.4 插件播放 1080p 工艺演示视频
（`02-complex-water-cut-reservoir.mp4`，195,754,417 B，98.04s，H.264/AAC）。
本机回环播放正常，但按真实现场常见的 8 Mbps 限速后：

| 带宽 | 开播耗时 | 30s 内实际播放 | 播放/墙钟 | waiting |
| --- | --- | --- | --- | --- |
| 16 Mbps | 7.9s | 18.6s | 0.62 | 2 |
| 8 Mbps | 12.3s | 11.5s | 0.39 | 2 |
| 4 Mbps | 21.4s | 11.6s | 0.39 | 2 |
| 2 Mbps | 40.0s | 5.5s | 0.18 | 1 |

waiting 事件都落在分片边界，例如：

```text
waiting@6.0  buf=6.0
playing@6.0  buf=12.0
waiting@12.0 buf=12.0
```

## 复现

1. 宿主项目启动 cyctron 与 `deno task view`（端口 8864），页面自动播放第一个视频；
2. CDP `Network.emulateNetworkConditions` 设 `downloadThroughput = 8 Mbps / 8`，
   从头播放 30 秒，记录 `video.currentTime`、`waiting/stalled` 与网络时序。

关键网络时序（8 Mbps，copy 切片）：

```text
index.m3u8   start 1.85s  ttfb 44ms  finish 1.90s
seg-00000.ts start 1.91s  ttfb 45ms  download 9.40s  8.40 MB
seg-00001.ts start 11.77s (上一片完成后 0.46s) download 11.76s 10.61 MB
seg-00002.ts start 24.10s (上一片完成后 0.57s) download …
```

- 分片**严格串行**：下一片在上一片 `loadingFinished` 后 0.46–0.57s 才开始；
- 首片 8.4 MB 在 8 Mbps 下需要约 8.4s，而它只承载 6s 内容；
- 第二片 10.61 MB 需要 11.8s，同样只承载 6s 内容。

## 原因

### 1. 默认 `-c copy`，切片码率等于源码率

`slice_command` 在 `transcode=false` 时使用 `-c copy`，HLS 分片保留源码率。
该素材 195 MB / 98.04s ≈ **15.9 Mbps**，单段 6s 分片 8.8–17.9 MB，VBR 峰值更高。
只要下行带宽低于这个值，下载就永远追不上播放。

### 2. VHS 串行下载整段，分片边界才能继续

浏览器端是 Video.js 8.23.7 内置 VHS（MSE），单码率 playlist。
VHS 默认一次只请求一个 segment，等整段下载并 append 后才请求下一段；
因此 8 Mbps 下 `waiting` 精确出现在 6s、12s 分片边界。

### 3. 单码率 playlist，没有 ABR 降档空间

m3u8 没有 `EXT-X-STREAM-INF`/master playlist，VHS 无法在带宽不足时切换低码率。

### 4. 缩短分片时长不是根因

用同一素材另做 `-hls_time 2`（实际 1.2/2.4s，首片 3.59 MB）对照，
8 Mbps 下 30 秒仍只播放 11.97s（0.40），waiting 4 次：

```text
waiting@2.4 buf=2.4
waiting@6.0 buf=6.0
waiting@8.4 buf=8.4
waiting@12.0 buf=12.0
```

小分片只带来两个好处：首片更小、开播更快；卡顿粒度更细。
总吞吐仍然受 `码率 > 带宽` 支配。

### 5. 转码后同一带宽完全流畅（对照）

对同一素材调用 `play { "transcode": true }`，插件生成 31 MB / 98s ≈ **2.5 Mbps**
的 HLS（仍 1920×1080），8 Mbps 下 30 秒播放 29.79s（0.99），**0 次 waiting**，
buffer 持续增长到 80s。

### 6. 服务端代理与 MIME 不是主因

- 本地回环直连 cyctron（44944）与经 dev_server 代理（8864）下载同一分片：
  0.021s vs 0.025s，代理开销可忽略；
- cyctron 对 m3u8 返回 `Content-Type: text/plain`，对 `.ts` 返回
  `application/octet-stream`。VHS 不校验这两个 MIME，故不影响当前链路；
  但 Safari 原生 HLS 依赖 `application/vnd.apple.mpegurl` / `video/mp2t`，
  后续如需原生 HLS 兼容，应在 cyctron 静态服务侧修正。

## 影响

- 局域网/现场带宽低于切片码率时，播放呈“播 6 秒、停几秒”的周期性卡顿；
- 首屏等待随分片大小线性增加（8 Mbps 下首片 8.4 MB ≈ 8.4s）；
- 目前只能由宿主项目显式传 `transcode: true` 缓解，默认路径没有提示。

## 建议

1. **默认或按需转码**：对浏览器播放的本地大文件提供 `transcode: "auto"` 或
   `quality`（如 `1080p/720p/480p`）参数，按素材码率自动决定；当前固定的
   `libx264 -crf 23` 已能把该素材降到约 2.5 Mbps，可作为默认弱网档。
2. **限制峰值码率**：转码分支可暴露 `-maxrate` / `-bufsize`，避免 VBR 分片出现
   瞬时高码率（copy 模式已观察到 2.4s 分片 7.46 MB、约 25 Mbps 的峰值）。
3. **`hls_time` 可配置**：2–4s 分片可显著缩短首播等待（首片从 8.4 MB 降到约
   3.6 MB），配合转码可进一步降低卡顿粒度。
4. **多码率 master playlist**：为同一素材生成 1–3 档码率，让 VHS 通过 ABR
   自适应；这是比“固定转码一档”更通用的方案。
5. **静态 MIME 规范化**（cyctron 侧）：`index.m3u8` → `application/vnd.apple.mpegurl`，
   `.ts` → `video/mp2t`，为 Safari 原生 HLS 留出兼容空间。

## 附：测试环境

| 项 | 值 |
| --- | --- |
| 系统 | Ubuntu 24.04 / x86_64 |
| 浏览器 | Chromium 155.0.8059.79 headless（无 GPU） |
| 播放器 | Video.js 8.23.7 + 内置 VHS |
| 插件 | videoplay_plugin 0.1.4 |
| cyctron | 1.0.22 |
| ffmpeg | ffmpeg_sidecar 6.1.1（7.0.2-static） |
| 宿主 | `yumen65_screen_web`（web-tkit + dev_server 代理） |

> 说明：headless 无 GPU 环境的 `droppedVideoFrames` 不代表真实设备，本 issue 的结论
> 只使用 `currentTime`、`waiting/stalled` 和网络时序，不依赖掉帧数据。

## 补充：CPU 降速（低端处理器）测试

使用 CDP `Emulation.setCPUThrottlingRate`、`setHardwareConcurrencyOverride` 模拟低端
处理器，**网络不限速**（排除带宽变量），每个组合播放 20 秒：

| 切片 | CPU 1x | 4x | 8x | 20x | 20x + 2 核 |
| --- | --- | --- | --- | --- | --- |
| copy 15.9 Mbps（倍速 / waiting / 掉帧） | 0.89 / 0 / 0 | 0.88 / 0 / 0 | 0.87 / 0 / 0 | 0.88 / 0 / 18 | **0.72 / 3 / 14** |
| transcode 2.5 Mbps（倍速 / waiting / 掉帧） | 0.99 / 0 / 0 | 0.99 / 0 / 0 | 0.99 / 0 / 0 | 1.00 / 0 / 0 | **1.00 / 0 / 0** |

- CPU 4x/8x 下两档都能正常播放：copy 版无 waiting、无掉帧。
- CPU 20x 时 copy 版 VHS 只 append 了 2 个分片（正常约 11 个），
  缓冲从 66s 降到 18s，出现 18 帧掉帧；叠加 2 核限制后出现 3 次 waiting，
  播放降到 0.72 倍速，`readyState` 掉到 1（缓冲耗尽）。
- 同条件下 transcode 版仍是 1.00 倍速、0 waiting、0 掉帧、缓冲 67.8s。
- copy 版在 1x 下也是 0.89 而非 1.00：首片
  `transmuxedPresentationStart=1.4`，属于启动偏移，不是卡顿。

结论：处理器极低时，高码率切片的 transmux/解码压力会被放大，与网络不足叠加形成卡顿；
转码同时降低了网络与 CPU 两侧的压力。低端设备建议默认使用转码档。

## 0.1.5 进展

- `play` / `prepare` 新增 `max_height`，转码时按源高度缩放（只缩不放）；
  前端在 4 核/4GB 及以下设备默认启用“低配模式（720p）”（`?lowend=1/0` 可覆盖），
  等效于本 issue 建议的固定质量档；
- 2 核及以下默认串行切片、单线程转码；Windows 下切片/转码进程降为
  `BelowNormal` 优先级，降低 CPU 侧争用；
- 前端 `waiting` / `stalled` / `error` 会显示在状态区，便于定位弱网卡顿；
- 缓存键包含 `max_height`，720p 与 copy/原分辨率转码互不覆盖；
- 仍未实现：按源码率自动选择转码（`quality: auto`）、`-maxrate/-bufsize`、
  可配置 `hls_time`、多码率 master playlist、cyctron 静态 MIME 规范化。
  低配模式需要用户/前端显式开启，默认路径仍为 `-c copy`。
