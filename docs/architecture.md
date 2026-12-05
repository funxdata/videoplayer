# 总体架构

## 1. 组件

```
┌──────────────────────────── 浏览器 ────────────────────────────┐
│  web/index.html                                                │
│   ├─ assets/videojs.min.js        Video.js 8（含 HLS/VHS）     │
│   └─ src/app.ts ──► src/videoplay/play.ts                      │
│                        │ fetch /videoplay_plugin (同源)        │
└────────────────────────┼───────────────────────────────────────┘
                         │ HTTP + FFI-Symbol
┌────────────────────────▼───────────────────────────────────────┐
│  cyctron（本地 HTTP 宿主，默认 127.0.0.1:44944）                │
│   ├─ /                静态文件：web/index.html                 │
│   ├─ /assets/*        静态文件：web/                           │
│   ├─ /media/*         静态文件：插件生成的 VOD HLS             │
│   ├─ /live/*          静态文件：插件生成的直播 HLS             │
│   └─ /videoplay_plugin ── libffi ──► libary/videoplay_plugin.dll│
└────────────────────────┬───────────────────────────────────────┘
                         │ C ABI（JSON in / JSON out，同步）
┌────────────────────────▼───────────────────────────────────────┐
│  videoplay_plugin（Rust cdylib，type = sys）                    │
│   ├─ health / info        能力与环境                            │
│   ├─ play / prepare       播放描述、本地切片任务                │
│   ├─ task / stop          任务查询与取消                        │
│   ├─ media_start/status/stop/list  RTMP 推流接收 / RTSP 拉流    │
│   └─ 后台线程：ffmpeg 子进程（切片、接收、拉流）                │
└────────────────────────┬───────────────────────────────────────┘
                         │ spawn
┌────────────────────────▼───────────────────────────────────────┐
│  ffmpeg（随包 sidecar，不链接进插件）                           │
│   ├─ 本地文件 → HLS VOD                                         │
│   ├─ -listen 1 → RTMP 推流接收 → HLS                            │
│   └─ -i rtsp://… → HLS                                          │
└─────────────────────────────────────────────────────────────────┘
```

| 组件 | 职责 | 不负责 |
|---|---|---|
| `web/` | 播放器 UI、任务进度、推流地址展示 | 媒体解析、切片、路径校验 |
| cyctron | HTTP 路由、静态资源、插件加载与调用 | 业务语义、转码 |
| `videoplay_plugin` | 源分类、校验、播放描述、任务/会话编排 | 渲染、DOM、UI 状态 |
| `ffmpeg_sidecar` | 随包提供 `ffmpeg` / `ffprobe` 二进制 | 业务状态、HTTP 服务 |
| ffmpeg | 解封装/转码/切片/推流接收 | 业务状态、HTTP 服务 |

**核心闭环**：`web → cyctron → videoplay_plugin → ffmpeg → HLS 文件 → cyctron 静态托管 → Video.js`。

## 2. 调用链

### 2.1 健康检查

```
GET/POST /videoplay_plugin
  FFI-Symbol: health
  → cyctron 解析插件名 videoplay_plugin
  → dlopen ./libary/videoplay_plugin.dll（缓存句柄）
  → 调用 post_health(json_in, json_out)
  → {"ok":true,"interface":"health","data":{...}}
```

`health` 同时返回 ffmpeg 是否可用、静态根目录和 RTMP 监听配置，便于排障。

### 2.2 本地文件点播

```
页面选择本地文件
  ↓ requestPlay(src)
POST /videoplay_plugin  FFI-Symbol: play  {"src":"D:/video/a.mp4"}
  ↓
videoplay_plugin::post_play
  ├─ 文件不存在        → file_not_found
  ├─ 命中缓存          → {state:"ready", url:"/media/<key>/index.m3u8"}
  └─ 未命中            → 创建任务，立即返回 {state:"preparing", task:"t1"}
  ↓
POST /videoplay_plugin  FFI-Symbol: task  {"id":"t1"}
  → {state:"running", progress:42}
（完成后）
POST /videoplay_plugin  FFI-Symbol: play  {"src":"D:/video/a.mp4"}
  → {state:"ready", url:"/media/<key>/index.m3u8"}
  ↓
player.src({ src: "/media/<key>/index.m3u8", type: "application/x-mpegURL" })
```

> cyctron 的 libary 调用同步运行在 mongoose 主线程，**禁止**在调用内等待 ffmpeg。
> 插件用 `OnceLock<Mutex<Registry>>` 保存任务，依靠 cyctron 的 dlopen 句柄缓存实现常驻。

### 2.3 RTMP 推流接收

```
POST /videoplay_plugin  FFI-Symbol: media_start
  {"stream":"demo","app":"live","mode":"push"}
  ↓ 插件创建会话，spawn：
  ffmpeg -listen 1 -i rtmp://127.0.0.1:1935/live/demo -c copy
         -f hls -hls_time 2 -hls_list_size 6 ...
         web/live/live/demo/index.m3u8
  ↓ 立即返回
  {rtmp_url:"rtmp://127.0.0.1:1935/live/demo",
   hls_url:"/live/live/demo/index.m3u8", state:"running"}

推流端（OBS）  ──RTMP──►  ffmpeg  ──写盘──►  web/live/live/demo/

POST /videoplay_plugin  FFI-Symbol: media_status  {"stream":"demo"}
  → {state:"running", hls_ready:true}
  ↓
player.src({ src: "/live/live/demo/index.m3u8", type: "application/x-mpegURL" })
```

### 2.4 RTSP/RTMP 拉流

```
media_start {stream:"cam01", mode:"pull", src:"rtsp://..."}
  → ffmpeg -rtsp_transport tcp -i rtsp://... → HLS
  → /live/live/cam01/index.m3u8
```

## 3. cyctron 插件协议要点

- 插件路径：`./libary/<name>.<ext>`，兼容 `lib<name>.<ext>`；
- 符号映射：`<HTTP 方法小写>_<FFI-Symbol>`（不带 `_v2`），
  `FFI-Symbol` 缺省为 `test`；
- C ABI：

```c
int fn(const char *json_in, char *json_out);
```

- 输出缓冲区由宿主提供（cyctron 1.0.22+ 为 1 MiB），插件写入 NUL 结尾 JSON，成功返回 `0`；
- 入参为 UTF-8 JSON，可为 `NULL`；query string 优先于 body；
- 插件保持无全局有害状态；`static` 状态可跨调用保留。

> cyctron 1.0.21 起统一调用无 `_v2` 的普通两参数符号；1.0.22 将输出缓冲从
> 64 KiB 提升到 1 MiB。本插件要求 **cyctron ≥ 1.0.22**；1.0.19 / 1.0.20 的
> `_v2` 五参数 ABI 不兼容。
>
> cyctron 1.0.20+ 默认只接受 loopback Host/Origin，局域网访问需显式
> `start -host 0.0.0.0` 并建议同时配置 `-token`；前端与 `web/dev_server.ts`
> 已支持通过 `?token=` / `CYCTRON_TOKEN` 携带令牌。

完整契约见 [plugin-api.md](./plugin-api.md)。

### 3.1 插件源码结构

参考其它 sys 插件模板，`plugin/src` 按“组件 + FFI”拆分：

```
plugin/src/
├── lib.rs
├── player/            ← videoplugin 的 FFI 接口
│   ├── ffi.rs         ← 普通 2 参数导出（post_play 等）
│   └── routes.rs      ← 路由、响应信封与业务 payload
└── utils/             ← 组件模块
    ├── cjson.rs       ← JSON 解析与宿主缓冲区写入
    ├── config.rs      ← 运行配置与 ffmpeg 探测
    ├── ffmpeg.rs      ← ffmpeg 命令构造与进度解析
    ├── jobs.rs        ← 切片任务、媒体会话与注册表
    └── source.rs      ← 播放源分类与 MIME
```

## 4. 目录与部署

```
<运行目录>/
├── cyctron(.exe)
├── web/                 ← web 包发布内容
│   ├── index.html
│   ├── assets/
│   ├── media/           ← 本地切片产物（运行时生成，已 gitignore）
│   └── live/            ← 推流/拉流 HLS 产物（运行时生成，已 gitignore）
├── libary/
│   ├── videoplay_plugin.dll   ← Linux: .so；Linux ARM64: .alib
│   ├── ffmpeg(.exe)           ← ffmpeg_sidecar sys 包（dytes 平铺安装）
│   ├── ffprobe(.exe)
│   └── ffmpeg_sidecar/  ← sidecar 包清单
└── bin/                 ← 兼容手工部署的旧位置
```

- `libary/` 被 cyctron 的 `.gitignore` 忽略，插件产物不入库；
- 覆盖 DLL 后必须重启 cyctron（句柄缓存）；
- 插件与 cyctron 架构一致（Windows x64 / Linux x64 / Linux arm64 / macOS universal2）；
- 发布使用 dytes：`web` 包（type `web`）与 `plugin` 包（type `sys`），各自 `dytes.json` 由 `dytes init` 生成；
- ffmpeg/ffprobe 由独立 `ffmpeg_sidecar` sys 包提供，`videoplay_plugin` 通过
  `dependencies-sys` 声明依赖；dytes 把 sys 包导出文件平铺到 `libary/`，
  插件按 `libary/` → `libary/bin/` → `bin/` → `PATH` 查找。

## 5. 线程与状态

| 资源 | 生命周期 | 并发 |
|---|---|---|
| cyctron 进程 | 常驻 | 主线程同步调用插件 |
| 插件 DLL | 首次调用加载，进程内常驻 | 调用来自主线程/worker，内部用锁保护可变状态 |
| 切片任务 | 插件进程内 | 每个任务一个后台线程，`try_wait` 轮询 + 取消标志 |
| 媒体会话 | 插件进程内 | 每个会话一个 supervisor 线程，200 ms 轮询 |
| ffmpeg 子进程 | 任务/会话生命周期 | 单任务单进程；RTMP `-listen 1` 单连接 |
| 播放器实例 | 页面生命周期 | 浏览器主线程，只切换 `src` 不重建 DOM |

## 6. 失败模式

| 现象 | 原因 | 处理 |
|---|---|---|
| 404 `Plugin Not Found` | 库不存在/符号不存在/返回非 0 | 检查 `libary/` 文件名、`FFI-Symbol`、重启 cyctron |
| `ffmpeg_not_found` | 未随包放置 ffmpeg，或 sidecar 未安装 | 执行 `dytes install sys videoplay_plugin` 自动安装 `ffmpeg_sidecar`；或放到 `libary/` / `bin/` / `libary/bin/`，或设置 `VIDEOPLAY_FFMPEG`；health 的 `missing` 会列出缺失项 |
| `file_not_found` | 本地路径不存在 | 提示用户检查路径 |
| `port_in_use` | 端口已有活跃推流会话 | 换端口或先 `media_stop` |
| 视频黑屏但接口成功 | 编码不兼容或 CORS | 使用 `transcode:true`；推流端改为 H.264/AAC |
| 推流状态 stopped | 推流端断开，ffmpeg 退出 | 重新推流或重新 `media_start` |
| 输出过大 | 单次响应超限 | 媒体不走 ABI，仅返回描述；单次 ≤ 1 MiB（cyctron 1.0.22+） |
