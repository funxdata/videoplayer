# 004 cyctron 任务调度与 videoplay jobs 的融合可行性

- 级别：P2
- 目标库：`funxdata/cyctron`（本仓只记录需求与评估，不直接修改 cyctron 代码）
- 位置：`src/realtime.c`、`src/ws_worker.c`、`src/event_pusher.c`
- 状态：open / 待决策

## 现状

cyctron 目前有两套“后台”能力，但都不是通用任务调度器：

1. `realtime.c`（WebSocket `bind/msg/status/remove`）
   - 任务表 + 互斥锁 + 每任务 NNG PUB `ipc:///tmp/cyctron_<uuid>.sock`；
   - `rt_start_task` 只做 `nng_pub0_open` / `nng_listen` 并调用插件
     `process_init`；
   - `rt_run` 是空实现，`on_tick` / `on_data` 字段从未被调用；
   - `rt_send_msg` 只走 `event_push`，没有真正投递到 NNG（todo 2.2）。
2. `ws_worker.c`（WebSocket `call`）
   - 固定 2 个 worker 线程 + 64 队列 + 每连接 16 并发；
   - 每个 job 是一次同步 FFI 调用，排队超时返回 `-7`，执行中不可抢占；
   - 1.0.21 起原样调用请求里的 `symbol`（普通两参数 ABI），不再固定拼 `_v2`。

因此当前“调度”主要是任务登记 + 事件通道，不是可提交、可取消、可查询的
长任务执行框架。

## videoplay jobs 的现状

- 每个切片任务一个后台线程，`max_jobs` 用全局槽位限制并发；
- 每个媒体会话一个 supervisor 线程，200ms 轮询 `try_wait`，支持 `kill` 取消；
- 任务/会话注册表由插件内的 `Mutex` 保护，状态为
  `queued/running/done/failed/stopped`；
- ffmpeg 是子进程，生命周期可能几分钟，需要进度、取消、日志尾部。

## 融合方案分级

### L1：事件化（高可行，建议先做）

- 插件保留 jobs 与 ffmpeg 子进程；
- cyctron 提供“插件 → 宿主”的事件通道（函数指针或独立 PUSH/PUB），
  插件在任务状态变化时推送 `task_changed`；
- 前端通过现有 WebSocket/SSE 订阅，不再每 500ms 调 `task` 轮询；
- 需要 cyctron：
  - 在 `process_init` / 新 ABI 中传入事件回调或 event sink；
  - 定义 `task` 事件格式与连接生命周期（WS 关闭不影响任务）。

### L2：调度下沉（中可行，改动较大）

把 `jobs` 的队列/并发/超时/状态机交给 cyctron：

- cyctron 新增 `job_submit` / `job_cancel` / `job_status`；
- 插件导出 `job_step` / `job_cancel`（短步骤），由 cyctron worker 调用；
- 需要 cyctron 先实现：
  - `rt_run` / `on_tick` 的真实调度循环；
  - 可取消的 worker 任务（当前执行中不可抢占）；
  - 任务级并发与租约/心跳（当前只有连接级串行）；
  - worker 数量可配置（固定 2 个不适合多路切片/推流）。
- 风险：ffmpeg 子进程仍归插件管，cyctron 无法直接 kill；最终只是
  “状态机下沉”，收益有限。

### L3：子进程托管（低可行，不建议）

由 cyctron 直接创建/回收 ffmpeg 子进程：

- 需要跨平台进程管理、日志、取消、僵尸回收、资源配额；
- 会让 cyctron 从 HTTP 宿主变成媒体运行时，边界过重；
- 更合适的是独立 worker 进程/服务，cyctron 只做路由与事件。

## 建议

1. 短期不要迁移 jobs；先把“任务状态”事件化，消除前端轮询；
2. 插件侧把 `jobs` 抽成 `JobBackend`（本地后端先实现），为未来接
   cyctron 调度留接口；
3. 如果要做 L2，先在 cyctron 完成 issue 003（普通 ABI 回退）与
   可取消 worker，再评估调度下沉；
4. 长期优先考虑独立 worker 进程，而不是把 ffmpeg 生命周期塞进 cyctron。

## 验收（L1）

- 切片/推流任务状态变化时，前端通过 WS/SSE 收到事件；
- 任务在浏览器断开后继续运行，重连后能通过 `task` 查询到；
- 不再需要 500ms 轮询。
