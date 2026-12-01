# 003 sys 包不含 ffmpeg/ffprobe，安装后无法切片

- 级别：P1
- 位置：`plugin/dytes.json`、`docs/usage.md` 第 2 节
- 状态：open

## 现象

`dytes install sys videoplay_plugin --version 0.1.1` 只安装 `libary/videoplay_plugin.so`。
启动 cyctron 后 health 显示：

```json
"capabilities": {
  "ffmpeg": false,
  "local_file_slicing": false,
  "rtmp_ingest": false,
  "rtsp_pull": false
}
```

此时 `play` 本地文件无法切片，只能直连 MP4。

## 复现

```bash
dytes install sys videoplay_plugin --version 0.1.1
./cyctron.bin start -port 44944
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: health" -H "Content-Type: application/json" -d '{}'
```

插件查找 `<cwd>/bin/ffmpeg` 等路径，但没有任何机制提供该文件。

## 影响

按文档安装后核心能力（HLS 切片、RTMP 接收、RTSP 拉流）全部不可用，
且 health 不给出“缺少 ffmpeg”的明确错误，用户只能从 `ffmpeg:false` 推断。

## 建议

- sys 包附带 `bin/ffmpeg`、`bin/ffprobe`（或作为独立 dytes 依赖声明），
  在 `dytes.json` 中增加对应 loader；
- 或在 `plugin/dytes.json` 增加依赖元数据，dytes 安装后自动准备；
- health 增加 `missing: ["ffmpeg", "ffprobe"]` 之类的诊断字段；
- `docs/usage.md` 说明各平台 ffmpeg 的获取与校验方式（当前只写“放入 bin/”）。
