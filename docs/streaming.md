# 流媒体与播放链路

本文件说明为什么不再使用 nginx / SRS，以及 `web → cyctron → videoplay_plugin` 的完整媒体链路。

## 1. 结论

- **不运行 nginx-rtmp-module，也不运行 SRS**；
- 媒体内核是 **ffmpeg**，由 `videoplay_plugin` 以子进程方式管理；
- 插件把 HLS 产物写入 cyctron 的静态根（`web/`），cyctron 只做静态托管；
- 借鉴 xiu 与 nginx-rtmp-module 的**协议与切片策略**，不把它们的服务进程作为运行时依赖。

```
浏览器(Video.js)
   │  POST /videoplay_plugin  (FFI-Symbol: play / prepare / task / media_start)
   ▼
cyctron :44944
   │  libffi / C ABI
   ▼
videoplay_plugin
   ├─ 本地文件 ──► ffmpeg -c copy → web/media/<key>/index.m3u8 + seg-*.ts
   ├─ RTMP 推流 ─► ffmpeg -listen 1 -i rtmp://… → web/live/<app>/<stream>/
   └─ RTSP 拉流 ─► ffmpeg -rtsp_transport tcp -i rtsp://… → web/live/<app>/<stream>/

浏览器再向 cyctron 请求 /media/... 或 /live/... 的静态 HLS 分片
```

## 2. 为什么不是 nginx / SRS

| 维度 | nginx-rtmp-module / SRS | 本项目（插件 + ffmpeg） |
|---|---|---|
| 部署 | 额外进程、额外配置、额外端口 | 跟随 cyctron 启动，无额外服务 |
| Windows | nginx-rtmp 功能受限；SRS 依赖构建链 | ffmpeg 单文件，跨平台 |
| 与业务集成 | 需要回调/外挂控制 | 插件直接持有任务与会话状态 |
| 媒体出口 | nginx/SRS 自己 HTTP 服务 | cyctron 静态文件路由 |
| 适用场景 | 服务器长期运行的多路直播 | 本地播放器、单机推流/点播 |

插件 ABI 只能返回 JSON（≤ 1 MiB），不能直接转发视频字节；因此 HLS 文件必须落到 cyctron 的静态目录。这是选择“插件管理 ffmpeg + cyctron 静态托管”的根本原因。

## 3. 借鉴了哪些部分

### 3.1 nginx-rtmp-module

参考其 HLS 模块的行为，用 ffmpeg 参数复刻：

| nginx-rtmp 行为 | 本项目对应 |
|---|---|
| `application live` + stream 名定位流 | `app` / `stream` 白名单与 `web/live/<app>/<stream>/` 目录 |
| `hls_fragment` 控制分片时长 | `-hls_time 2`（直播）/ `-hls_time 6`（点播） |
| `hls_window` 控制播放列表窗口 | `-hls_list_size 6` |
| `hls_cleanup` 删除旧分片 | `-hls_flags delete_segments` |
| 直播播放列表不写结束标记 | `-hls_flags omit_endlist` |
| 追加模式、独立分片 | `-hls_flags append_list+independent_segments` |
| 推流断开后结束会话 | ffmpeg 进程退出 → 插件会话状态 `stopped` |

### 3.2 xiu

参考其“协议库 + stream hub + 输出协议”的分层，以及 HLS 播放列表模型：

- 当前不引入 xiu 作为运行时，避免 `axum` / `aws-sdk-s3` / `tokio` 等重依赖进入插件；
- 未来需要**多路 RTMP、GOP 缓存、HTTP-FLV 或 WebRTC** 时，可评估直接嵌入 xiu 的 `rtmp`、`hls`、`httpflv` crate（MIT 许可）或引入其 `streamhub` 设计；
- 当前单路推流用 ffmpeg `-listen 1` 已足够。

### 3.3 ffmpeg

- 本地文件：`-c copy` 优先，秒级完成；编码不兼容时传 `transcode: true` 转 H.264/AAC；
- RTMP 推流接收：`-listen 1` 让 ffmpeg 充当单连接 RTMP server；
- RTSP/RTMP 拉流：`-rtsp_transport tcp`；
- 进度：`-progress pipe:1`，插件按 `out_time_us` 计算百分比。

## 4. 播放链路

### 4.1 本地文件点播

```
web  ?src=D:\video\a.mp4
  → play
      ├─ 命中缓存：{state:"ready", url:"/media/<key>/index.m3u8"}
      └─ 未命中：{state:"preparing", task:"t1"}，后台 ffmpeg 切片
  → task("t1") 轮询进度
  → play 再次请求 → ready
  → Video.js 拉取 /media/<key>/index.m3u8 与分片
```

切片命令基线：

```bash
ffmpeg -i input.mp4 -c copy \
  -f hls -hls_time 6 -hls_playlist_type vod \
  -hls_flags independent_segments \
  -hls_segment_filename web/media/<key>/seg-%05d.ts \
  web/media/<key>/index.m3u8
```

产物目录：

```
web/media/<key>/
├── index.m3u8
├── seg-00000.ts
├── ...
└── ffmpeg.log
```

缓存键：`规范路径 + 文件大小 + mtime`，FNV-1a 64。

### 4.2 RTMP 推流接收

```
1. web → media_start {stream:"demo"}
2. 插件返回 {rtmp_url:"rtmp://127.0.0.1:1935/live/demo", hls_url:"/live/live/demo/index.m3u8"}
3. OBS 推流到 rtmp_url
4. 插件启动的 ffmpeg 接收并写 HLS
5. web 轮询 media_status，hls_ready=true 后播放 hls_url
```

接收命令：

```bash
ffmpeg -listen 1 -i rtmp://127.0.0.1:1935/live/demo -c copy \
  -f hls -hls_time 2 -hls_list_size 6 \
  -hls_flags delete_segments+omit_endlist+append_list+independent_segments \
  -hls_segment_filename web/live/live/demo/seg-%05d.ts \
  web/live/live/demo/index.m3u8
```

限制：`-listen 1` 同时只接受一个连接；多路推流需要多个端口，或后续改用嵌入式 RTMP server（xiu `rtmp` crate）。

### 4.3 RTSP/RTMP 拉流

```
media_start {stream:"cam01", mode:"pull", src:"rtsp://192.168.1.10/stream"}
  → ffmpeg -rtsp_transport tcp -i rtsp://... → HLS → /live/live/cam01/index.m3u8
```

## 5. 协议支持范围

| 协议 | 作为输入 | 作为浏览器播放 | 说明 |
|---|---|---|---|
| MP4 / WebM / OGG | ✅ | ✅ | 小文件可直接渐进播放 |
| HLS | ✅ | ✅ | Video.js VHS |
| RTMP | ✅（推流/拉流） | ❌ | 插件转为 HLS |
| RTSP | ✅（拉流） | ❌ | 插件转为 HLS |
| HTTP-FLV | ❌ | ❌ | 规划中，参考 xiu `httpflv` |
| WebRTC | ❌ | ❌ | 规划中 |

## 6. 低端机调优

低端处理器或机械盘上，同时切片多个大文件会造成 CPU/磁盘争用，表现为页面卡顿。

- 2 核及以下的机器默认串行切片（`max_jobs=1`）并用单线程转码（`ffmpeg_threads=1`）；
  4 核及以上默认并行 2；可用 `VIDEOPLAY_MAX_JOBS` / `VIDEOPLAY_FFMPEG_THREADS` 覆盖；
- 本地切片/转码子进程在 Windows 上以低于浏览器的优先级运行，减少播放时的 CPU 争抢；
- 优先 `-c copy`，只有编码不兼容时才选择转码；
- 1080p 高码率源在低配机器上仍可能因解码能力不足掉帧：转码时传
  `max_height: 720`（或 `480`）生成低分辨率副本；前端检测到 4 核/4GB 及以下
  设备会默认勾选“低配模式（720p）”；
- 前端任务轮询从固定 500 ms 逐步退避到 1.5 s，降低低端机上的主线程压力；
- 切源前前端会先 `pause()` 旧源，复用同一个 Video.js 实例；
- 详细压测方法见 [stress-test.md](./stress-test.md)。

## 7. 失败模式

| 现象 | 原因 | 处理 |
|---|---|---|
| `ffmpeg_not_found` | 未找到 ffmpeg（sidecar 未安装） | 执行 `dytes install sys videoplay_plugin` 自动安装 `ffmpeg_sidecar`；或放到 `libary/` / `libary/bin/` / `bin/`，或设置 `VIDEOPLAY_FFMPEG` |
| `port_in_use` | 端口已有活跃推流会话 | 换端口或先 `media_stop` |
| 推流地址连不上 | 插件未启动 / 端口未监听 | 先 `media_start`，确认 `health.capabilities.rtmp_ingest` |
| 播放 404 | HLS 产物不在 `web_root` 下 | 检查 `health.config.web_root` |
| HLS 的 Content-Type 为 `text/plain` | cyctron 静态表未映射 `.m3u8` / `.ts` | Video.js VHS 通过 XHR 解析不受影响；若用 Safari 原生 HLS，需在 cyctron 增加 `m3u8` / `ts` MIME |
| 黑屏但接口成功 | 编码不是 H.264/AAC | 本地文件用 `transcode:true`；推流端改为 H.264/AAC |
| 推流断开后状态 stopped | ffmpeg 退出 | 重新推流或重新 `media_start` |

## 7. 参考

- nginx-rtmp-module：<https://github.com/arut/nginx-rtmp-module>
- xiu：<https://github.com/harlanc/xiu>（MIT）
- ffmpeg HLS muxer：<https://ffmpeg.org/ffmpeg-formats.html#hls-2>
- ffmpeg RTMP protocol（`listen`）：<https://ffmpeg.org/ffmpeg-protocols.html#rtmp>
