# 002 dytes 安装 videoplayer web 包失败，且 0.1.1 未进入线上索引

- 级别：P1
- 位置：`web/dytes.json`、发布索引 `webs/packages.json`
- 状态：部分解决（索引已恢复；安装器行为仍待 dytes 修复）

## 现象 1：0.1.0 安装校验失败

```bash
dytes install web videoplayer --version 0.1.0 --no-init
# 下载: webs/videoplayer/0.1.0/assets/videoplayer_app_0_1_0.js
# 下载完成: .../web/videoplayer/videoplayer_app_0_1_0.js
# 安装失败: 校验失败，已删除文件: .../web/videoplayer/assets/videoplayer_app_0_1_0.js
#           No such file or directory
```

`dytes` 把导出文件写到了 `web/videoplayer/<文件名>`，校验却按清单键
`assets/videoplayer_app_0_1_0.js` 查找，路径少了 `assets/` 一级。
`dytes update` 在宿主项目里同样失败，`web/videoplayer/` 只留下部分文件。

## 现象 2：0.1.1 已发布但索引没有

- `git tag` 有 `v0.1.1`；
- GitHub Actions `Video Web v0.1.1` 的 Publish 步骤成功；
- 但 `dytes install web videoplayer --version 0.1.1` 报
  `线上只有 0.1.0（无法满足声明版本）`。

`v0.1.0` 与 `v0.1.1` 两个 tag 在同一分钟推送，两个 workflow 并发更新
`webs/packages.json`，索引很可能被先完成的 0.1.0 覆盖。

## 影响

宿主项目无法通过 dytes 获得 web 包资源；只能改为在项目内手工复制
`videojs.min.js` / `videojs.css`，与“使用 videoplayer 包”的预期不一致。

## 建议

- 重新发布 web 0.1.1（或修正发布 workflow，串行化同一包的索引更新，
  例如对 `packages.json` 做读改写重试或加锁）；
- 修正 web 包导出路径，使下载目标与 `exports` 键一致；
- `docs/usage.md` 的部署样例改成与实际安装产物一致。

## 处理（2026-12-01）

- 本仓 `video_web.yml` 的 concurrency 已改为固定组 `video-web-publish`
  （`cancel-in-progress: false`），不同 tag 不再并发改写同一个 `packages.json`；
  插件与 sidecar workflow 同样改为固定组。
- “导出路径少 `assets/`”属于 dytes 安装器行为，需要在 dytes 侧修；本仓已确认
  `web/dytes.json` 的键与实际产物一致。
- 仍待运维：重新发布 `web-v0.1.1`，确认 `webs/packages.json` 出现 0.1.1。

## 校验（2026-12-02）

- `web-v0.1.2` 已发布并进入线上索引：`dytes install web videoplayer --version 0.1.2`
  可以下载全部导出文件（`index.html`、`videoplayer_app_0_1_2.js`、`videojs.min.js`、CSS）。
- 但 dytes 0.2.27 的安装器仍按“文件名”落盘：
  `web/videoplayer/videojs.css`，而校验按清单键 `assets/css/videojs.css` 查找，
  报 `读取文件大小失败: .../web/videoplayer/assets/css/videojs.css`。
- 结论：发布侧（本仓）问题已解决；安装失败属于 dytes 安装器，需在 `dytescn/dytes`
  修复导出路径映射后关闭本 issue。

## 校验（2026-12-02，0.1.5）

- `web-v0.1.5` 已发布并进入线上索引：`dytes install web videoplayer --version 0.1.5`
  输出 `远程版本: 0.1.5` 并开始下载 `webs/videoplayer/0.1.5/*`。
- 本机 dytes 0.2.26 仍安装失败：下载的 `index.html` 为 1973 B（LF），安装器
  期望 2014 B（1973 + 41 个 CRLF），报 `文件大小不匹配`；属于 dytes 在
  Windows 上的换行/导出路径问题，不是包内容问题。
- 建议测试机使用 dytes ≥ 0.2.32；发布侧仍保持 `web/dytes.json` 的 exports
  与实际产物一致。

## 校验（2026-12-03，Linux / dytes 0.2.31）

- 环境：Ubuntu 26.04（目标机 192.168.2.140），dytes 0.2.31，宿主项目
  `yumen65_screen`（`dytes.json` 依赖 `yumen65_screen_web 0.1.0`）。
- `dytes update` 在 Linux 上同样失败，排除 Windows 换行因素：

```text
更新 Web 资源: videoplayer (声明版本 0.1.2)
  远程版本: 0.1.5
  下载: webs/videoplayer/0.1.5/assets/css/videojs.css -> .../web/videoplayer/assets/css/videojs.css
  下载进度: 100.0% (47973/47973)
  下载完成: .../web/videoplayer/videojs.css
  更新 videoplayer 失败: 校验失败，已删除文件: .../web/videoplayer/assets/css/videojs.css:
      读取文件大小失败: .../web/videoplayer/assets/css/videojs.css: No such file or directory (os error 2)
```

- 下载内容完整（`videojs.css` 47973 B，sha256 与清单一致），问题仍是
  「按 basename 落盘、按 exports 完整路径校验」；
- `dytes update` 退出码 1，`web/videoplayer/` 残留
  `base.css`、`videojs.css`、`videoplayer_app_0_1_5.js`、`index.html`，缺 `assets/` 子目录；
- 已作为 I-23 记入 `dytescn/dytes` 的 `docs/issues.md`（含源码位置
  `src/update/update_webs.rs:93-109`、`src/update/loader.rs:301-311`）。
- 发布侧无需变更；本条目保持 open，等 dytes 修复后关闭。

## 校验（2026-12-05，Windows / dytes 0.2.33）

- 环境：Windows 11，dytes **0.2.33**（`self-update --check` 显示为当前最新），
  宿主 `yumen98_screen_web`（web-tkit + `.dytes/env` 运行目录）。
- `dytes test` 与 `dytes update --dir .dytes/env` 均在安装 web 0.1.6 时失败：

```text
下载: webs/videoplayer/0.1.6/assets/css/base.css -> .../.dytes/env/web/videoplayer/assets/css/base.css
下载完成: .../.dytes/env/web/videoplayer/base.css
更新 videoplayer 失败: 校验失败，已删除文件: .../web/videoplayer/assets/css/base.css:
    读取文件大小失败: .../web/videoplayer/assets/css/base.css: 系统找不到指定的路径。 (os error 3)
```

- 0.2.26 的 `index.html` 1973 / 2014 B 大小不匹配在 0.2.33 下不再出现，
  但「按 basename 落盘、按 `exports` 完整路径校验」的核心问题仍在，只是报错点
  从 `index.html` 移到了 `assets/css/base.css`。
- 同一环境下 core/sys 安装正常：cyctron 1.0.23、videoplay_plugin 0.1.7、
  ffmpeg_sidecar 6.1.2；health 为 `version:"0.1.7"`、`missing:[]`。
- 结论：仍需在 dytes 侧修复；发布侧保持 `web/dytes.json` 键与产物一致即可。
  宿主暂时只能复制 web 包资源（见 024）。
