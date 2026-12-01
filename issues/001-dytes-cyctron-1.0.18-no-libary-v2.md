# 001 dytes 线上 cyctron 1.0.18 无法加载 videoplay_plugin（libary v2）

- 级别：P0
- 位置：依赖发布（`core/cyctron`）+ `plugin/src/lib.rs` 的 ABI
- 状态：open

## 现象

按 `docs/usage.md` 用 dytes 安装依赖并启动 cyctron 后，插件端点始终 404：

```bash
dytes install core cyctron --version 1.0.18
dytes install sys videoplay_plugin --version 0.1.1

./cyctron.bin start -port 44944
curl -X POST http://127.0.0.1:44944/videoplay_plugin \
  -H "FFI-Symbol: health" -H "Content-Type: application/json" -d '{}'
# {"error":404,"message":"Plugin Not Found"}
```

## 复现

1. `dytes install core cyctron --version 1.0.19` → `线上只有 1.0.18（无法满足声明版本）`；
2. 使用 1.0.18 启动后访问 `/videoplay_plugin` 404；
3. `nm -D libary/videoplay_plugin.so` 只导出 `post_health_v2` 等 v2 符号；
4. `strings cyctron.bin`（1.0.18）没有 `_v2` 相关字符串，插件调用走 v1 接口。

源码对比：cyctron v1.0.19 的 `src/handler_libary.c` 才引入
`call_local_dyn_libffi_v2` 与 `"%s_%s_v2"` 符号拼接。

## 影响

`docs/usage.md` 已注明需要 cyctron 1.0.19+（libary v2），但 dytes 线上 core 包
最新仍是 1.0.18。按文档安装得到的组合**完全不可用**，且 404 没有区分
“插件未找到 / ABI 不兼容”，排查成本很高。

## 建议

- 将 cyctron v1.0.19 发布到 dytes `core/cyctron`（或把 v2 插件的 ABI 要求写进
  `dependencies-core` 的最小版本约束）；
- 在 cyctron 1.0.18 上加载 v2 插件时输出明确日志（ABI 不匹配），而不是静默 404；
- `docs/usage.md` 增加“cyctron 版本检查”命令与失败表现说明。
