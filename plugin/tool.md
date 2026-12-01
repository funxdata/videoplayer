#### 视频播放依赖与运行方式

本项目**不使用 nginx / SRS**。媒体处理由 `videoplay_plugin` 管理的 ffmpeg 子进程完成，HLS 产物写入 cyctron 静态根目录（`web/`）。

##### 1. 安装 / 放置 ffmpeg

推荐把 ffmpeg 作为随包 sidecar：

```
<cyctron 运行目录>/
├── bin/
│   ├── ffmpeg.exe
│   └── ffprobe.exe
├── libary/
│   └── videoplay_plugin.dll
└── web/
```

也可以放在 `<运行目录>/libary/bin/`，或通过环境变量指定：

```bash
VIDEOPLAY_FFMPEG=D:/tools/ffmpeg.exe
VIDEOPLAY_FFPROBE=D:/tools/ffprobe.exe
```

Windows 构建可从 <https://www.gyan.dev/ffmpeg/builds/> 获取；Linux 使用包管理器安装即可（`sudo apt install ffmpeg`）。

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
```

完整接口见 [../docs/plugin-api.md](../docs/plugin-api.md)，流媒体链路见 [../docs/streaming.md](../docs/streaming.md)。
