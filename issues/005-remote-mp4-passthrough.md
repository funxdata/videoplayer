# 005 远程 / 站内 MP4 原样返回，前端容易误用直连大文件

- 级别：P2
- 位置：`plugin/src/source.rs`、`docs/plugin-api.md` 第 4 节
- 状态：open

## 现象

`play` 对远程 URL 与站内路径不切片，直接返回原地址：

```bash
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: play" -H "Content-Type: application/json" \
  -d '{"src":"http://127.0.0.1:8864/assets/video/a.mp4"}'
# data.state = "ready", data.url = "http://127.0.0.1:8864/assets/video/a.mp4"
```

`videojs` 会直接请求整个 MP4。对 100–200MB 的素材，浏览器会一次性展开下载与解码，
页面明显卡顿（本项目实测单个视频 190MB）。

`docs/plugin-api.md` 已写明“远程资源原样返回；浏览器不能直接播放的协议由前端决定”，
但对 HTTP MP4 这类**浏览器能播放但不应直连**的情况没有提示。

## 影响

前端按接口返回的 `url` 直接播放是最自然的实现，恰恰会踩中大文件直连问题；
需要前端额外知道“必须传服务器本地绝对路径才会切片”。

## 建议

- 在 `play` 返回中增加 `requires_local_path: true`（或 `sliced: false`）等字段，
  让前端能明确判断当前是切片结果还是直通地址；
- 或对超过阈值（如 20MB）的远程 MP4 自动切片；
- 文档用醒目段落说明：**大文件请传服务器本地绝对路径**，不要传站内 URL；
- 支持 `file://` URI，方便后端或桌面壳把安装目录拼成路径。
