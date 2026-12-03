# 023 低配 kiosk 上 1080p 播放卡顿：WebKit 合成开关与 GStreamer 插件缺失

- 级别：P1
- 发现日期：2026-12-03
- 环境：Ubuntu 26.04 / Intel i5-4200M（2 核 4 线程）/ 7.2 GB；WebKitGTK 2.52；
  screen 1.0.9（Xwayland）；cyctron 1.0.22；videoplay_plugin 0.1.5；
  ffmpeg_sidecar 6.1.1；宿主 `yumen65_screen_web` 0.1.1
- 视频：1920×1080@25fps、H.264 Main、16.3 Mbps、98s；copy 切片 6s/片（单片 7–17 MB）
- 状态：已修复（现场配置，2026-12-03）

## 现象

kiosk 播放 1080p 工艺演示视频时画面轻微卡顿、不跟手，鼠标/页面响应正常。
系统整体 CPU 未跑满（约 58% 空闲），内存与磁盘无压力。

## 实测

在同一页面、同一视频、1920×1080 窗口下，用 WebKitGTK 加载
`http://127.0.0.1:44944/`，每 2s 读取 `video.currentTime` 与
`getVideoPlaybackQuality()`：

| 条件 | 墙钟 | 视频进度 | 实际呈现帧 | dropped |
| --- | --- | --- | --- | --- |
| `WEBKIT_DISABLE_COMPOSITING_MODE=1` | 35.99s | 35.11s（0.975×） | 414 帧（≈11.8fps） | 11（2.7%） |
| 不设该变量（默认合成） | 34.19s | 34.11s（1.00×） | 853 帧（≈24.5fps） | 0 |

辅助测量：

- 1080p H.264 软解（`ffmpeg -f null`）约 4× 实时，解码不是瓶颈；
- 720p `libx264 veryfast crf23` 实时转码约 1.7–2.0×，但会占用约 3 个逻辑核；
- 视频停止时 WebKit 主线程仍约 29% 单核（页面 1s 实时数据刷新与图表重绘）；
- `gst-inspect-1.0 h264parse` / `tsdemux` 缺失，WebKit 启动日志报
  `GStreamer element h264parse not found`；仅安装 `gstreamer1.0-libav`、
  `plugins-base`、`plugins-good`；
- 系统无 VA-API 解码器（无 `gstreamer1.0-vaapi`、无 `i965-va-driver`），
  WebKit 使用 `avdec_h264` 软解。

## 根因

宿主启动脚本 `~/funxappp/start-kiosk.sh` 硬编码：

```bash
export WEBKIT_DISABLE_COMPOSITING_MODE=1
```

该开关让 WebKitGTK 走软件合成路径，1080p 视频帧的呈现被砍掉约一半
（414 vs 853 帧），表现为持续轻微卡顿。当前 WebKitGTK 2.52 + Xwayland +
i915 环境默认合成可用，不再需要此绕过。

## 处理

1. `start-kiosk.sh` 注释掉 `WEBKIT_DISABLE_COMPOSITING_MODE=1`
   （备份 `start-kiosk.sh.bak-20261203`），重启 screen/cyctron；
2. 安装 `gstreamer1.0-plugins-bad`，补齐 `h264parse`、`tsdemux`；
3. 复测：默认合成下 0 dropped，播放速度 1.00×。

## 低配模式评估

- 宿主 `isLowEndDevice()` 在 WebKit 下拿不到 `navigator.deviceMemory`，
  只按 `hardwareConcurrency <= 2` 判断；本机 4 逻辑核因此不会自动启用 720p；
- 但合成修复后，1080p copy 在 4 线程 i5 上已 0 丢帧，实时转码反而要占用
  约 3 个逻辑核，与播放叠加可能引入新的卡顿与首播等待；
- 结论：**暂不把 WebKit 4 逻辑核默认判为低配**。仍保留手动
  `?lowend=1` / “低配模式（720p）”作为兜底。

## 后续可选优化

1. 首次导入时离线预生成 720p HLS（目标 0.8–2.5 Mbps），播放直接 copy，
   避免播放时实时转码；
2. 低配 profile 使用 2s 分片，改善首播与 seek 粒度（020 已验证弱网吞吐不变）；
3. 评估 `i965-va-driver` + `gstreamer1.0-vaapi`，用 Haswell 硬解降低 CPU；
4. 低配模式下降低页面数据刷新频率（1s → 2–5s），减少主线程与视频呈现竞争。

## 关联

- `issues/005`：低配机器卡顿的插件侧修复（0.1.5）；
- `issues/020`：弱网 HLS 卡顿与 720p 转码分析；
- `issues/022`：宿主 videojs 静态资源路径约定。
