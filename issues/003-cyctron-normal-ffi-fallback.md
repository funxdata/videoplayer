# 003 cyctron 1.0.19+ 只调用 `_v2` 符号，普通 2 参数插件返回 404

- 级别：P1
- 目标库：`funxdata/cyctron`（本仓只记录需求，不直接修改 cyctron 代码）
- 位置：`src/handler_libary.c` 的符号拼接、`src/calldyn.c`
- 状态：open

## 现象

`videoplay_plugin` 按官方 `rust_demo` 模板只导出普通 2 参数接口：

```c
int post_play(const char *json_in, char *json_out);
```

cyctron 1.0.18 的 `call_local_dyn_libffi` 可以调用；但 1.0.19+ 在
`handler_libary.c` 中固定拼接：

```c
snprintf(final_symbol, sizeof(final_symbol), "%s_%s_v2", method, ffi_symbol);
```

没有 `_v2` 符号时直接 404 `Plugin Not Found`。这样所有按普通 ABI 开发的
插件（包括官方 `examples/rust_demo`）在 1.0.19+ 上都不可用。

同类问题也存在于：

- `ws_worker.c`：WebSocket `call` 固定拼 `symbol_v2`；
- `handler_sse.c`：默认调用 `sse_next_v2`。

## 影响

- 插件必须额外导出 `_v2` 才能在新 cyctron 上工作，ABI 选择被写死在宿主；
- 与官方 `rust_demo` 模板不一致，第三方插件容易踩坑；
- 错误只表现为 404，无法区分“插件不存在”和“ABI 符号不存在”。

## 建议（cyctron 侧）

- 符号解析增加回退：先尝试 `<method>_<symbol>_v2`，`dlsym` 失败后再尝试
  `<method>_<symbol>`（普通 2 参数 ABI）；
- 两种 ABI 的调用分支按实际命中的符号选择，输出缓冲区分别使用
  `call_local_dyn_libffi_v2` / `call_local_dyn_libffi`；
- 可选：支持 `FFI-ABI` 头或配置项显式指定 `v1` / `v2`；
- 404 时在日志中记录尝试过的符号与 `dlerror`。

## 验收

- 只导出 `post_play` 的 `videoplay_plugin` 在 cyctron 1.0.19+ 上
  `/videoplay_plugin` 返回 200；
- 同时导出 `post_play` 与 `post_play_v2` 的插件仍优先走 v2；
- 两种 ABI 的失败路径都能在日志中看到具体符号。
