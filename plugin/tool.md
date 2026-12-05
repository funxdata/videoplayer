#### 视频播放依赖与运行方式

本项目**不使用 nginx / SRS**。媒体处理由 `videoplay_plugin` 管理的 ffmpeg 子进程完成，HLS 产物写入 cyctron 静态根目录（`web/`）。

> 插件使用普通两参数 C ABI，要求 **cyctron ≥ 1.0.22**（1.0.21 输出缓冲仅
> 64 KiB；1.0.19 / 1.0.20 的 `_v2` ABI 不兼容）。cyctron 1.0.20+ 默认仅监听
> loopback，局域网访问需 `start -host 0.0.0.0 -token <token>`。

##### 1. 安装 / 放置 ffmpeg

推荐直接通过 dytes 安装，`ffmpeg_sidecar` 会作为 `videoplay_plugin` 的
`dependencies-sys` 自动就位：

```bash
dytes install sys videoplay_plugin
```

安装后的运行目录：

```
<cyctron 运行目录>/
├── bin/                       ← 兼容手工部署的旧位置
├── libary/
│   ├── videoplay_plugin.dll   ← Linux: videoplay_plugin.so；Linux ARM64: videoplay_plugin.alib
│   ├── ffmpeg.exe             ← ffmpeg_sidecar（Linux/macOS/ARM 无 .exe）
│   ├── ffprobe.exe
│   └── ffmpeg_sidecar/        ← sidecar 包清单
└── web/
```

也可以手工放到 `<运行目录>/bin/`、`libary/`、`libary/bin/`，或通过环境变量指定：

```bash
VIDEOPLAY_FFMPEG=D:/tools/ffmpeg.exe
VIDEOPLAY_FFPROBE=D:/tools/ffprobe.exe
```

`ffmpeg_sidecar` 固定 FFmpeg 6.1.1（GPL，含 libx264），产物来源与 SHA-256 见
[`ffmpeg_sidecar/versions.json`](../ffmpeg_sidecar/versions.json)；
Linux ARM64 使用 `ffmpeg-linux-arm64` 产物，macOS 为 arm64 + x86_64 的 universal2。
在 Linux ARM64 上安装需要 dytes ≥ 0.2.33（`arm` 平台键）。

##### 2. 本地文件切片

```bash
ffmpeg -i input.mp4 -c copy \
  -f hls -hls_time 6 -hls_playlist_type vod \
  -hls_flags independent_segments \
  -hls_segment_filename web/media/<key>/seg-%05d.ts \
  web/media/<key>/index.m3u8
```

插件会自动执行上述命令；如果编码不是 H.264/AAC，调用 `play` 时传 `transcode: true`。

##### 3. RTMP 推流接收

```bash
ffmpeg -listen 1 -i rtmp://127.0.0.1:1935/live/demo -c copy \
  -f hls -hls_time 2 -hls_list_size 6 \
  -hls_flags delete_segments+omit_endlist+append_list+independent_segments \
  -hls_segment_filename web/live/live/demo/seg-%05d.ts \
  web/live/live/demo/index.m3u8
```

OBS 推流地址：`rtmp://127.0.0.1:1935/live/demo`。
播放地址：`http://127.0.0.1:44944/live/live/demo/index.m3u8`。

##### 4. 验证

```bash
cargo test --manifest-path plugin/Cargo.toml
cargo build --release --manifest-path plugin/Cargo.toml
cd web && deno check src/app.ts

curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: health" -d '{}'
# 期望 capabilities.ffmpeg=true，missing=[]
```

完整接口见 [../docs/plugin-api.md](../docs/plugin-api.md)，流媒体链路见 [../docs/streaming.md](../docs/streaming.md)。
