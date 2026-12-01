# ffmpeg sidecar（手工部署备用）

正式发布时 ffmpeg/ffprobe 由独立的 `ffmpeg_sidecar` sys 包提供，执行
`dytes install sys videoplay_plugin` 会自动安装到 `libary/`，**不需要**往这里放文件。

只有在手工调试、且没有使用 dytes 时，才把平台对应的 `ffmpeg` / `ffprobe`
放到这里（Windows 为 `ffmpeg.exe`、`ffprobe.exe`）。可执行文件不随仓库提交
（见根目录 `.gitignore`）；也可以用环境变量覆盖：

```bash
VIDEOPLAY_FFMPEG=D:/tools/ffmpeg.exe
VIDEOPLAY_FFPROBE=D:/tools/ffprobe.exe
```

查找顺序见 `docs/plugin-api.md` 的「运行配置」一节。
