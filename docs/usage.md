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
- `ffmpeg` / `ffprobe`：由独立的 `ffmpeg_sidecar` sys 包提供，安装后位于 `libary/`；
- 不使用 nginx / SRS；媒体只通过 cyctron 静态文件输出。

### 1.1 用 dytes 安装（推荐）

```bash
dytes install sys videoplay_plugin
```

`videoplay_plugin` 在 `dytes.json` 中声明了 `dependencies-sys.ffmpeg_sidecar`，
dytes 会一并安装 `libary/ffmpeg`、`libary/ffprobe`（Windows 为 `.exe`）。
安装完成后直接启动 cyctron 即可切片、拉流和接收 RTMP，无需手工准备 ffmpeg。

当前版本（插件 0.1.8 / web 0.1.7）的显式安装与验证：

```bash
dytes install sys videoplay_plugin --version 0.1.8
dytes install web videoplayer --version 0.1.7
```

- 建议使用 dytes ≥ 0.2.33；Linux ARM64 必须 ≥ 0.2.33（旧版没有 `arm`
  平台键），Windows 旧版还可能把 LF 文件按 CRLF 计算大小，报
  `文件大小不匹配`（见 `issues/002`）；
- 安装后 `health` 应返回 `version:"0.1.8"`、`missing:[]`，
  `config.cpu_cores` / `config.transcode_max_height` 可用于确认低配参数；
   Linux ARM64 的 `arch` 为 `aarch64`，`warnings` 应为空；
- 前端资源文件名应为 `assets/videoplayer_app_0_1_7.js`。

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
├── libary/
│   ├── videoplay_plugin.so
│   ├── ffmpeg
│   ├── ffprobe
│   └── ffmpeg_sidecar/
└── web/
    ├── index.html
    └── assets/
        └── videoplayer_app_0_1_7.js
```

手工部署时也可以把 ffmpeg/ffprobe 放进 `bin/` 或 `libary/bin/`；
插件对三个位置都会查找。

### ffmpeg 查找顺序

1. `VIDEOPLAY_FFMPEG` / `VIDEOPLAY_FFPROBE`
2. `<cwd>/bin/`、`<cwd>/tools/`、`<cwd>/libary/`、`<cwd>/libary/bin/`
3. cyctron 可执行文件目录及其 `bin/`、`tools/`、`libary/`、`libary/bin/`
4. `PATH`

Unix 下如果找到的文件没有执行位，插件会补一次 `0755`（dytes 下载产物需要）。

## 3. 启动

```bash
cd <运行目录>
./cyctron.exe start -port 44944
```

打开：

```text
http://127.0.0.1:44944/
```

覆盖 DLL 后必须重启 cyctron（句柄缓存）。插件使用普通 2 参数接口
（`post_play` 等，不带 `_v2`）：要求 cyctron ≥ 1.0.22（1.0.21 也可运行，
但输出缓冲只有 64 KiB；1.0.19 / 1.0.20 不兼容）。cyctron 1.0.20+ 默认只监听
loopback，局域网访问需加 `-host 0.0.0.0`，并建议同时用 `-token` 或
`CYCTRON_TOKEN` 开启鉴权。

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

如果设备性能较低、播放 1080p 高码率仍有掉帧，勾选 **“低配模式（720p）”**：

- 页面在 4 核且 4GB 及以下设备上会自动勾选；
- 也可用 URL 参数强制开关：`?lowend=1` / `?lowend=0`；
- 插件会以 `max_height: 720` 转码，源高度不足 720 时不会放大；
- 首次播放需要等待转码完成，之后命中缓存直接播放；
- 低配模式等价于“转码” + 720p 限高，不需要再单独勾选转码。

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

cyctron 1.0.20+ 默认只监听 loopback；需要局域网访问时用 `-host 0.0.0.0`，
并建议同时开启 token。cyctron 与前端代理使用同一个 `CYCTRON_TOKEN`：

```bash
# 终端 1
cd .dytes && ./cyctron.exe start -host 0.0.0.0 -token secret

# 终端 2
cd web && CYCTRON_TOKEN=secret deno task view
```

直接访问 cyctron 页面时，把 token 放在页面 URL：
`http://127.0.0.1:44944/?token=secret&src=D:/video/a.mp4`。前端会把 token
带到插件请求（`Authorization: Bearer`）与本地 HLS 地址（`?token=`）；
外部绝对媒体地址不会附加 token。

### 4.5 宿主自定义 UI 集成

内置的 `assets/videoplayer_app_0_1_7.js` 是完整 demo 页面（播放源输入框、RTMP 控件），
不是可复用库。宿主自定义 UI（播放列表、自动连播、主题）时，请复用
`web/src/videoplay/play.ts`：

- web 0.1.7 起，包的 `exports` 增加
  `"./src/videoplay/play.ts": "src/videoplay/play.ts"`；通过 dytes 安装后通常位于
  `web/videoplayer/src/videoplay/play.ts`，可直接在 Deno 宿主中 import，
  升级时随包更新，无需复制源码。
- 若 dytes 的 web 包安装问题（issue 002）尚未修复，可手工复制同版本的
  `web/src/videoplay/play.ts` 到宿主，并记录 sha256 以便升级比对。
- 宿主需自行引入 `assets/videojs.min.js` 与 `assets/css/videojs.css`；
  `play.ts` 依赖全局 `videojs`，不把播放器打进包。
- 宿主需提供与页面同源的 `/videoplay_plugin`、`/media/*`、`/live/*` 代理，
  可参考 `web/dev_server.ts`；cyctron token 通过 `Authorization: Bearer`
  （插件请求）与 `?token=`（HLS）传递。
- 常用导出：`requestPlay`、`prepare`、`waitForTask`、`startMedia`、`mediaStatus`、
  `stopMedia`、`waitForMediaReady`、`createVideoPlayer`、`isLowEndDevice`。

示例（Deno，路径按宿主实际安装位置调整）：

```ts
import { createVideoPlayer } from "../videoplayer/src/videoplay/play.ts";

const player = createVideoPlayer(document.getElementById("player")!);
await player.play("/video/01.mp4", { maxHeight: 720, transcode: true });
```

### 4.6 离线预切片（推荐用于 kiosk / 低配设备）

固定视频可以在部署阶段预先切片，避免运行时切片占用 CPU、产生等待：

```bash
# 720p HLS（4 秒分片，关键帧对齐）
python scripts/preslice.py \
  --src /data/videos \
  --out .dytes/env/web/pre \
  --height 720 --hls-time 4

# 同时生成 720p MP4，供 WebKitGTK / screen 的原生 <video> 播放
python scripts/preslice.py \
  --src /data/videos \
  --out .dytes/env/web/pre \
  --height 720 --hls-time 4 --mp4
```

- 默认生成 `<out>/<slug>/index.m3u8`、分片和 `<out>/manifest.json`；
- `--mp4` 额外生成 `<out>/<slug>.mp4`（`faststart`）；
- 输出目录应位于 cyctron web root 下，前端可直接播放
  `/pre/<slug>/index.m3u8` 或 `/pre/<slug>.mp4`；
- 也可以把 `/pre/...` 站内路径传给 `play`，插件会按直通 URL 返回；
- `--height 0` 表示流拷贝；`--maxrate 3M` 可限制码率；
- RK3588 测试机上 `h264_v4l2m2m` 无法打开编码设备，预切片默认使用
  `libx264`（约 35 秒处理 97 秒 1080p → 720p）。

播放内核选择：

| 内核 | HLS 切片 | 1080p 原生 MP4 | 建议 |
|---|---|---|---|
| Chromium（RK MPP） | ✅ 25 fps，0 丢帧 | ✅ 25 fps，0 丢帧 | 优先；GPU/硬解均可用 |
| WebKitGTK（screen） | ❌ 卡在首帧 | ⚠️ 1080p 约 1 fps | 用预切片 720p MP4，避免 HLS |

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

# 低配机器：转码并限制输出高度为 720p
curl -X POST $BASE/videoplay_plugin \
  -H "FFI-Symbol: prepare" -H "Content-Type: application/json" \
  -d '{"path":"D:/video/a.mp4","transcode":true,"max_height":720}'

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
| `VIDEOPLAY_MAX_JOBS` | 切片并发数 | 2 核及以下 `1`，否则 `2` |
| `VIDEOPLAY_FFMPEG_THREADS` | 转码编码线程数 | 2 核及以下 `1`，否则 `2` |
| `VIDEOPLAY_TRANSCODE_MAX_HEIGHT` | 转码输出最大高度 | `0`（不限制） |
| `CYCTRON_TOKEN` | `deno task view` 代理注入的 cyctron token | 空（不鉴权） |

2 核及以下默认串行切片；低端机播放 1080p 高码率仍卡顿时，可在页面勾选
“低配模式（720p）”（或 URL 加 `?lowend=1`），详见 [stress-test.md](./stress-test.md)。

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
| `ffmpeg_sidecar/`（sys） | `.github/workflows/video_ffmpeg.yml` | `ffmpeg-v6.1.2` |
| `plugin/`（sys） | `.github/workflows/video_plugin.yml` | `plugin-v0.1.8` |
| `web/`（web） | `.github/workflows/video_web.yml` | `web-v0.1.7` |

```bash
# 先发布 ffmpeg sidecar，再发布依赖它的插件
git tag ffmpeg-v6.1.2 && git push origin ffmpeg-v6.1.2
git tag plugin-v0.1.8 && git push origin plugin-v0.1.8

# 前端单独发布（当前版本 0.1.7）
git tag web-v0.1.7 && git push origin web-v0.1.7
```

`ffmpeg_sidecar` 的产物由 `scripts/fetch_ffmpeg_sidecar.py` 从固定 release 下载并校验 SHA-256；
`arm` 平台对应 Linux ARM64（`ffmpeg-linux-arm64.gz`），macOS 会合并 arm64 + x86_64 为
universal2。发布顺序必须是 sidecar 先于插件，否则消费方安装插件时传递依赖尚未上线
（dytes 只会告警）。

不再支持统一 `v*` tag：插件、web、sidecar 版本各自独立，请分别推送
`plugin-v*` / `web-v*` / `ffmpeg-v*`。

Workflow 使用 `dytescn/dytes` Action 与内置官方凭证，不需要在仓库配置 S3 参数。
本地手动发布：

```bash
dytes publish --dir plugin
dytes publish --dir web
```

## 9. 排查

| 现象 | 处理 |
|---|---|
| `Plugin Not Found` | 检查 `libary/videoplay_plugin.dll`、`FFI-Symbol`，重启 cyctron；插件使用普通 2 参数接口（`post_play`），需要 cyctron ≥ 1.0.22（1.0.19 / 1.0.20 的 `_v2` ABI 不兼容） |
| `ffmpeg_not_found` / health `missing` | 执行 `dytes install sys videoplay_plugin` 安装 `ffmpeg_sidecar`，或设置 `VIDEOPLAY_FFMPEG`；确认 `libary/ffmpeg` 有执行位 |
| `file_not_found` | 使用本地绝对路径；确认文件存在 |
| `port_in_use` | RTMP 端口已有活跃会话，换端口或先 `media_stop` |
| 页面 403 Origin | 用 `deno task view` 代理，或直接通过 cyctron 页面访问 |
| 播放卡顿 | WebKit kiosk 先确认未设置 `WEBKIT_DISABLE_COMPOSITING_MODE=1`（会让 1080p 呈现帧减半，见 `issues/023`），并安装 `gstreamer1.0-plugins-bad`（补 `h264parse`/`tsdemux`）；仍卡再勾选“低配模式（720p）”（或 `?lowend=1`），并降低 `VIDEOPLAY_MAX_JOBS` / `VIDEOPLAY_FFMPEG_THREADS`，参考 stress-test |
| 推流后无画面 | 推流端使用 H.264/AAC；查看 `.dytes/web/live/.../ffmpeg.log` |
