# 022 宿主集成缺少 videojs 静态资源的路径约定

- 级别：P2
- 发现日期：2026-12-03
- 位置：`web/dytes.json` 的 `exports`、宿主 `index.html` 的引用
- 状态：open（现场已手工复制绕过）
- 关联：021 的「`videojs` 没有随包发布」细节展开（同一批宿主问题）

## 现象

videoplayer 的 web 包（0.1.2 / 0.1.5）导出的是：

```json
"./assets/videojs.min.js": "assets/videojs.min.js",
"./assets/css/videojs.css": "assets/css/videojs.css"
```

而宿主 `yumen65_screen_web` 的 `index.html` 引用的是：

```html
<link rel="stylesheet" href="/assets/vendor/videojs.css" />
<script src="/assets/vendor/videojs.min.js"></script>
```

宿主自己的 web 包 `exports` 没有包含 `assets/vendor/*`，dytes 也不会替宿主复制，
生产环境（cyctron 静态服务）打开页面时 `videojs` 未定义，`overview.ts` 的
`Pe()` 在 `videojs(...)` 处中断，视频区一直停在「正在检测 videoplayer 插件…」。

在 kiosk 上补齐 `assets/vendor/videojs.min.js`、`assets/vendor/videojs.css`
并在 `index.html` 引入后，视频恢复（另外还需要系统有 `gstreamer1.0-libav`）。

## 影响

- 每个接入 videoplayer 的宿主都要手工复制一份 videojs（约 0.7 MB），容易漏；
- 版本漂移：本次 videoplayer 0.1.5 的 `assets/videojs.min.js` 是 687604 B，
  宿主仓库 `assets/vendor/videojs.min.js` 是 687656 B（差 52 B），无法确认是否同版本；
- 生产部署没有 `/video-manifest` 时，宿主还要自己补一个端点（见 yumen65 issue 001）。

## 建议

1. web 包导出时同时提供 `assets/vendor/videojs.min.js` / `assets/vendor/videojs.css`
   布局，或在 `docs/usage.md` 明确「宿主需把这两个文件复制到自己的静态目录并引入」；
2. 发布说明里标注 videojs 的版本号与 sha256，宿主可校验；
3. 宿主的 `index.html` 若由 screen 生成（不引第三方脚本），建议由 app.js 自带
   videojs 加载逻辑，避免依赖生成模板。

## 现场处理

```bash
VJS=https://packages.funxdata.com/webs/videoplayer/0.1.5
curl -fsSL -o web/yumen65_screen_web/assets/vendor/videojs.min.js "$VJS/assets/videojs.min.js"
curl -fsSL -o web/yumen65_screen_web/assets/vendor/videojs.css   "$VJS/assets/css/videojs.css"
```

并在宿主 `app.js` 顶部注入 `<script>` / `<link>` 的加载（见
`kitos/ops/73-yumen65-0.1.1-fix.sh`）。

## 关联

- `funxdata/videoplayer` issues/002：dytes 安装 web 包失败（导出路径问题，dytes I-23）；
- `funxdata/yumen65_screen_web` issues/001：0.1.1 发布缺口（vendor、Linux app.js、04/05）。
