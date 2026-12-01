# 004 health 返回的 version 与包版本不一致

- 级别：P2
- 位置：`plugin/Cargo.toml`、`plugin/src/lib.rs`、`plugin/dytes.json`
- 状态：open

## 现象

- `plugin/dytes.json`：`"version": "0.1.1"`（dytes 安装到 0.1.1）；
- 插件 `health.data.version`：`"0.1.0"`。

```bash
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: health" -H "Content-Type: application/json" -d '{}'
# {"data":{"name":"videoplay_plugin","version":"0.1.0",...}}
```

`plugin/Cargo.toml` 仍为 `version = "0.1.0"`，`lib.rs` 的版本字符串也未同步。

## 影响

无法通过 health 判断实际加载的插件版本；排查“是否更新了插件”
（docs/usage.md 要求覆盖 DLL 后重启 cyctron）时会产生误判。

## 建议

- 版本号统一由 `CARGO_PKG_VERSION` 生成，`dytes.json` 与 `Cargo.toml` 在发布
  workflow 中做一致性校验（类似 web 包的 tag 校验）。
