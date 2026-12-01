# 使用说明

本文是 `videoplayer` 的日常使用入口；设计细节见 [architecture.md](./architecture.md) 与 [plugin-api.md](./plugin-api.md)。

## 1. 运行组成

```text
浏览器 (web/) → cyctron :44944 → videoplay_plugin → ffmpeg → HLS 文件
                                      ↑                         ↓
                                      └──── cyctron 静态托管 ────┘
```

- `plugin/`：`videoplay_plugin.dll`，由 cyctron 通过 libary 加载；
- `web/`：Video.js 页面，由 cyctron 或 `deno task view` 提供；
- `ffmpeg` / `ffprobe`：随包 sidecar，放在运行目录的 `bin/`；
- 不使用 nginx / SRS；媒体只通过 cyctron 静态文件输出。

## 2. 构建与部署

```bash
# 插件
cargo build --release --manifest-path plugin/Cargo.toml

# 前端（修改 web/src 后需重跑）
cd web && deno task pack && cd ..
```

推荐运行目录：

```text
<运行目录>/
├── cyctron.exe
├── bin/
│   ├── ffmpeg.exe
│   └── ffprobe.exe
├── libary/
│   └── videoplay_plugin.dll
└── web/
    ├── index.html
    └── assets/
        └── videoplayer_app_0_1_0.js
```

也可以不复制，直接用项目内 `.dytes/` 作为运行目录（已 gitignore）。

### ffmpeg 查找顺序

1. `VIDEOPLAY_FFMPEG` / `VIDEOPLAY_FFPROBE`
2. `<cwd>/bin/`、`<cwd>/tools/`、`<cwd>/libary/bin/`
3. cyctron 可执行文件目录及其 `bin/`、`tools/`、`libary/bin/`
4. `PATH`

## 3. 启动

```bash
cd <运行目录>
./cyctron.exe start -port 44944
```

打开：

```text
http://127.0.0.1:44944/
```

覆盖 DLL 后必须重启 cyctron（句柄缓存）。cyctron 需要 **libary v2**（1.0.19+）。

## 4. 页面使用

### 4.1 本地文件

在“播放源”输入框填写本地绝对路径，例如：

```text
D:/video/a.mp4
```

点击“播放”：

1. 插件检查是否已有切片缓存；
2. 未命中则后台执行 ffmpeg，页面显示切片进度；
3. 完成后自动播放 `/media/<key>/index.m3u8`。

如果编码不是 H.264/AAC，勾选 **“转码为 H.264/AAC”**。

### 4.2 远程地址

输入 `https://.../a.m3u8`、`https://.../a.mp4` 等地址即可直接播放。

### 4.3 RTMP 推流

1. 在“RTMP 推流”输入流名称，例如 `demo`；
2. 点击“开始接收”，页面显示：
   ```text
   推流地址：rtmp://127.0.0.1:1935/live/demo
   HLS：/live/live/demo/index.m3u8
   ```
3. OBS 推流到上述 `rtmp://` 地址；
4. 收到第一个 HLS 分片后页面自动播放。

停止推流接收：点击页面“停止”，或调用 `media_stop`。

### 4.4 开发模式

```bash
# 终端 1：cyctron
cd .dytes && ./cyctron.exe start -port 44944

# 终端 2：前端（静态 + 反向代理到 44944）
cd web && deno task view
```

打开：

```text
http://127.0.0.1:8864/?src=D:/video/a.mp4
```

`deno task view` 使用 `web/dev_server.ts`，把 `/videoplay_plugin`、`/media/*`、`/live/*`
代理到 cyctron，避免跨端口 Origin 403。原生 toolkit 服务器用 `deno task view:toolkit`。

## 5. HTTP API

```bash
BASE=http://127.0.0.1:44944

# 健康检查
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: health" -H "Content-Type: application/json" -d '{}'

# 播放描述 / 自动切片
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: play" -H "Content-Type: application/json" \
  -d '{"src":"D:/video/a.mp4"}'

# 显式切片
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: prepare" -H "Content-Type: application/json" \
  -d '{"path":"D:/video/a.mp4"}'

# 查询任务
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: task" -H "Content-Type: application/json" -d '{"id":"t1"}'

# 启动 RTMP 接收
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: media_start" -H "Content-Type: application/json" \
  -d '{"stream":"demo","mode":"push"}'

# 查询 / 停止
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: media_status" -H "Content-Type: application/json" -d '{"stream":"demo"}'
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: media_stop" -H "Content-Type: application/json" -d '{"stream":"demo"}'
```

完整字段、错误码见 [plugin-api.md](./plugin-api.md)。

## 6. 配置

| 环境变量 | 作用 | 默认 |
|---|---|---|
| `VIDEOPLAY_WEB_ROOT` / `CYCTRON_WEB_ROOT` | 静态根目录 | `<cwd>/web` |
| `VIDEOPLAY_FFMPEG` | ffmpeg 路径 | 自动探测 |
| `VIDEOPLAY_FFPROBE` | ffprobe 路径 | 自动探测 |
| `VIDEOPLAY_RTMP_BIND` | RTMP 监听地址 | `127.0.0.1` |
| `VIDEOPLAY_RTMP_PORT` | RTMP 端口 | `1935` |
| `VIDEOPLAY_MAX_JOBS` | 切片并发数 | `min(2, CPU 核数)` |
| `VIDEOPLAY_FFMPEG_THREADS` | 转码编码线程数 | `min(2, CPU 核数)` |

低端机建议 `VIDEOPLAY_MAX_JOBS=1`、`VIDEOPLAY_FFMPEG_THREADS=1`，详见 [stress-test.md](./stress-test.md)。

## 7. 压力测试

```bash
python scripts/stress_play.py
python scripts/stress_play.py --clips 6 --seconds 20 --play-rounds 100
python scripts/stress_play.py --skip-rtmp
```

## 8. 发布

两个包分别对应两个 workflow：

| 包 | workflow | 发布 tag |
|---|---|---|
| `plugin/`（sys） | `.github/workflows/video_plugin.yml` | `plugin-v0.1.0` 或 `v0.1.0` |
| `web/`（web） | `.github/workflows/video_web.yml` | `web-v0.1.0` 或 `v0.1.0` |

```bash
# 两个包一起发布
git tag v0.1.0
git push origin v0.1.0

# 或单独发布
git tag plugin-v0.1.0 && git push origin plugin-v0.1.0
git tag web-v0.1.0 && git push origin web-v0.1.0
```

Workflow 使用 `dytescn/dytes` Action 与内置官方凭证，不需要在仓库配置 S3 参数。
本地手动发布：

```bash
dytes publish --dir plugin
dytes publish --dir web
```

## 9. 排查

| 现象 | 处理 |
|---|---|
| `Plugin Not Found` | 检查 `libary/videoplay_plugin.dll`、`FFI-Symbol`，重启 cyctron |
| `ffmpeg_not_found` | 放置 `bin/ffmpeg.exe` 或设置 `VIDEOPLAY_FFMPEG` |
| `file_not_found` | 使用本地绝对路径；确认文件存在 |
| `port_in_use` | RTMP 端口已有活跃会话，换端口或先 `media_stop` |
| 页面 403 Origin | 用 `deno task view` 代理，或直接通过 cyctron 页面访问 |
| 播放卡顿 | 降低 `VIDEOPLAY_MAX_JOBS` / `VIDEOPLAY_FFMPEG_THREADS`，参考 stress-test |
| 推流后无画面 | 推流端使用 H.264/AAC；查看 `.dytes/web/live/.../ffmpeg.log` |
