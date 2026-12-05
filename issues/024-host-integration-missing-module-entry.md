# 024 宿主自定义播放器时缺少可直接导入的网页插件模块

- 级别：P2
- 发现日期：2026-12-05
- 位置：`web/dytes.json` 的 `exports`、`web/src/videoplay/play.ts`
- 状态：已处理（web 0.1.7：`exports` 增加 `play.ts`，并补宿主集成文档）
- 关联：002（web 包 dytes 安装失败）、022（videojs 静态资源路径约定）

## 现象

web 包 `exports` 只发布：

```json
"./index.html": "index.html",
"./assets/videoplayer_app_0_1_6.js": "assets/videoplayer_app_0_1_6.js",
"./assets/videojs.min.js": "assets/videojs.min.js",
"./assets/css/base.css": "assets/css/base.css",
"./assets/css/videojs.css": "assets/css/videojs.css"
```

其中 `videoplayer_app_0_1_6.js` 是由 `web/src/app.ts` 打包出的**完整演示页面**
（播放源输入框、RTMP 控件、播放器），不是可复用的库；真正的插件封装在
`web/src/videoplay/play.ts`，但它既没有出现在 `exports` 中，也没有发布成
npm / JSR 包。

宿主 `yumen98_screen_web` 需要自定义 UI（自动连播、播放列表、红黄主题），
无法直接 import 该模块，只能：

- 复制 `web/src/videoplay/play.ts`（13290 B，web 0.1.6）到宿主；
- 自行引入 `web/assets/videojs.min.js` / `videojs.css`；
- 自行提供 `/video-manifest` 与 `deno task view` 反向代理。

## 影响

- 每个接入的宿主都要复制一份 `play.ts`，升级时需手动同步；
- 宿主的调用方式容易与上游修复漂移（token、`limitRenditionByPlayerDimensions`、
  切片取消、`max_height` 等）；
- `docs/usage.md` 只描述 web 内置 demo 页面，没有「宿主集成」章节。

## 建议

1. 在 `web/dytes.json` 增加 `"./src/videoplay/play.ts": "src/videoplay/play.ts"`，
   或在 `docs/usage.md` 明确「自定义 UI 请复制 `web/src/videoplay/play.ts`」；
2. 发布说明附上 `play.ts` 与 videojs 资源的版本 / sha256（与 022 一致）；
3. 长期可提供可 import 的模块入口（如 `@funxdata/videoplayer`），避免宿主复制源码。

## 现场处理（yumen98_screen_web，2026-12-05）

- `src/lib/videoplayer/play.ts` 逐字复制自上游 `web/src/videoplay/play.ts`
  （commit `2c11fd8`，web 0.1.6，13290 B）；
- Video.js 使用 `web/assets/` 的 0.1.6 资源，sha256 记录在宿主
  `assets/vendor/README.md`；
- 宿主 `dev_server.ts` 代理 `/videoplay_plugin`、`/media/`、`/live/`，并提供
  `/video-manifest`；
- 实测环境：cyctron 1.0.23 + videoplay_plugin 0.1.7 + ffmpeg_sidecar 6.1.2，
  HLS 切片、自动连播与循环选中均正常。

## 处理结果（web 0.1.7，2026-12-05）

- `web/dytes.json` 的 `exports` 增加
  `"./src/videoplay/play.ts": "src/videoplay/play.ts"`，宿主安装后可直接引用
  同版本源码；
- `docs/usage.md` 新增「4.5 宿主自定义 UI 集成」，说明直接引用 / 复制 / 代理 /
  Video.js 资源约定；
- 随 `web-v0.1.7` 发布；长期方案（独立 npm/JSR 模块）仍未实施，见「建议 3」。
