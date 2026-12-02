//! 后台任务：本地文件切片、RTMP 推流接收 / 拉流。
//!
//! cyctron 的 libary 调用同步运行在 mongoose 主线程，因此这里所有耗时操作都在
//! 独立线程里执行；插件内用 `OnceLock<Mutex<Registry>>` 保存跨调用的任务状态，
//! 依靠 cyctron 对 dlopen 句柄的缓存实现常驻。

use crate::utils::config::Config;
use crate::utils::ffmpeg;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_millis(200);
const LOG_TAIL_BYTES: u64 = 8192;
/// 已结束任务/会话在注册表中的保留时间与数量上限。
const FINISHED_TTL_MS: u128 = 10 * 60 * 1000;
const MAX_FINISHED_TASKS: usize = 128;
const MAX_FINISHED_SESSIONS: usize = 64;
/// 拉流会话在 ffmpeg 异常退出后的最大重试次数与退避秒数。
const MAX_PULL_RESTARTS: u32 = 3;
const PULL_RESTART_DELAYS: [u64; 3] = [1, 5, 30];

#[derive(Debug, Clone)]
pub struct JobError {
    pub code: &'static str,
    pub message: String,
}

impl JobError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

pub type JobResult<T> = Result<T, JobError>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// 本地文件切片任务
// ---------------------------------------------------------------------------

struct Registry {
    tasks: HashMap<String, Arc<Task>>,
    sessions: HashMap<String, Arc<Session>>,
    next: u64,
}

fn registry() -> &'static Mutex<Registry> {
    static REG: OnceLock<Mutex<Registry>> = OnceLock::new();
    REG.get_or_init(|| {
        Mutex::new(Registry {
            tasks: HashMap::new(),
            sessions: HashMap::new(),
            next: 1,
        })
    })
}

fn is_finished_state(state: &str) -> bool {
    matches!(state, "done" | "failed" | "stopped")
}

fn task_finished_at(task: &Task) -> Option<u128> {
    let state = lock(&task.state);
    is_finished_state(&state.state).then_some(state.updated_ms)
}

fn session_finished_at(session: &Session) -> Option<u128> {
    let state = lock(&session.state);
    is_finished_state(&state.state).then_some(state.updated_ms)
}

/// 回收过期的已结束任务/会话，避免插件常驻时注册表只增不减（issue 009）。
///
/// 保留最近 `FINISHED_TTL_MS` 内的条目，并对已结束条目设置数量上限；
/// 调用方必须持有 registry 锁。
fn prune_registry(reg: &mut Registry) {
    let now = now_ms();

    let mut finished: Vec<(String, u128)> = reg
        .tasks
        .iter()
        .filter_map(|(id, task)| task_finished_at(task).map(|at| (id.clone(), at)))
        .collect();
    let mut kept = Vec::new();
    for (id, at) in finished.drain(..) {
        if now.saturating_sub(at) > FINISHED_TTL_MS {
            reg.tasks.remove(&id);
        } else {
            kept.push((id, at));
        }
    }
    if kept.len() > MAX_FINISHED_TASKS {
        kept.sort_by_key(|(_, at)| *at);
        let remove = kept.len() - MAX_FINISHED_TASKS;
        for (id, _) in kept.into_iter().take(remove) {
            reg.tasks.remove(&id);
        }
    }

    let mut finished: Vec<(String, u128)> = reg
        .sessions
        .iter()
        .filter_map(|(id, session)| session_finished_at(session).map(|at| (id.clone(), at)))
        .collect();
    let mut kept = Vec::new();
    for (id, at) in finished.drain(..) {
        if now.saturating_sub(at) > FINISHED_TTL_MS {
            reg.sessions.remove(&id);
        } else {
            kept.push((id, at));
        }
    }
    if kept.len() > MAX_FINISHED_SESSIONS {
        kept.sort_by_key(|(_, at)| *at);
        let remove = kept.len() - MAX_FINISHED_SESSIONS;
        for (id, _) in kept.into_iter().take(remove) {
            reg.sessions.remove(&id);
        }
    }
}

/// 全局切片槽位：限制同时运行的 ffmpeg 切片进程，避免低端机磁盘/CPU 抖动。
struct Slots {
    active: Mutex<usize>,
    cv: Condvar,
}

fn slots() -> &'static Slots {
    static SLOTS: OnceLock<Slots> = OnceLock::new();
    SLOTS.get_or_init(|| Slots {
        active: Mutex::new(0),
        cv: Condvar::new(),
    })
}

struct SlotGuard;

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let slots = slots();
        let mut active = lock(&slots.active);
        *active = active.saturating_sub(1);
        slots.cv.notify_one();
    }
}

/// 等待一个执行槽位；排队期间也响应任务取消。
fn acquire_slot(limit: usize, cancel: &AtomicBool) -> Option<SlotGuard> {
    let slots = slots();
    let mut active = lock(&slots.active);
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if *active < limit {
            *active += 1;
            return Some(SlotGuard);
        }
        active = match slots.cv.wait_timeout(active, POLL) {
            Ok((guard, _)) => guard,
            Err(err) => err.into_inner().0,
        };
    }
}

struct TaskState {
    state: String,
    progress: Option<f64>,
    message: String,
    updated_ms: u128,
}

pub struct Task {
    id: String,
    input: PathBuf,
    out_dir: PathBuf,
    url: String,
    cache_key: String,
    cancel: AtomicBool,
    state: Mutex<TaskState>,
}

impl Task {
    fn new(id: String, input: PathBuf, out_dir: PathBuf, key: String) -> Self {
        Self {
            id,
            input,
            out_dir,
            url: Config::media_url(&key),
            cache_key: key,
            cancel: AtomicBool::new(false),
            state: Mutex::new(TaskState {
                state: "queued".into(),
                progress: None,
                message: "排队中".into(),
                updated_ms: now_ms(),
            }),
        }
    }

    fn ready(key: &str, input: PathBuf) -> Self {
        Self {
            id: format!("cache:{key}"),
            input,
            out_dir: PathBuf::new(),
            url: Config::media_url(key),
            cache_key: key.to_string(),
            cancel: AtomicBool::new(false),
            state: Mutex::new(TaskState {
                state: "done".into(),
                progress: Some(100.0),
                message: "命中切片缓存".into(),
                updated_ms: now_ms(),
            }),
        }
    }

    fn set(&self, state: &str, progress: Option<f64>, message: impl Into<String>) {
        let mut s = lock(&self.state);
        s.state = state.to_string();
        s.progress = progress;
        s.message = message.into();
        s.updated_ms = now_ms();
    }

    fn set_progress(&self, progress: f64) {
        let mut s = lock(&self.state);
        if s.state == "running" && s.progress.is_none_or(|p| progress > p) {
            s.progress = Some(progress);
            s.updated_ms = now_ms();
        }
    }

    fn is_active(&self) -> bool {
        matches!(
            lock(&self.state).state.as_str(),
            "queued" | "running" | "stopping"
        )
    }

    pub fn view(&self) -> Value {
        let s = lock(&self.state);
        let url = (s.state == "done").then(|| self.url.clone());
        json!({
            "id": self.id,
            "state": s.state,
            "progress": s.progress,
            "message": s.message,
            "url": url,
            "input": self.input.to_string_lossy(),
            "cache_key": self.cache_key,
            "updated_at": s.updated_ms,
        })
    }
}

/// 由绝对路径 + 文件大小 + mtime + 切片模式计算稳定的缓存键（FNV-1a 64）。
///
/// `transcode` 与 `max_height` 必须参与哈希：同一个文件可能同时存在流拷贝、
/// 原始分辨率转码与 720p/480p 转码多份产物，不能互相命中（issue 007）。
pub fn cache_key_for(
    input: &Path,
    transcode: bool,
    max_height: Option<u32>,
) -> std::io::Result<String> {
    let canonical = fs::canonicalize(input)?;
    let meta = fs::metadata(&canonical)?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    let mut bytes = Vec::new();
    bytes.extend_from_slice(canonical.to_string_lossy().as_bytes());
    bytes.extend_from_slice(&meta.len().to_le_bytes());
    bytes.extend_from_slice(&mtime.to_le_bytes());
    bytes.extend_from_slice(if transcode { b"transcode" } else { b"copy" });
    // 只有显式限制高度时才追加字节，保持历史转码缓存的键不变。
    if transcode {
        if let Some(height) = max_height {
            bytes.extend_from_slice(b"height");
            bytes.extend_from_slice(&height.to_le_bytes());
        }
    }
    Ok(format!("{:016x}", fnv1a(&bytes)))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// 播放列表里是否至少有一个可用的分片文件（非注释行且文件存在、非空）。
///
/// 直播只依赖这个判断：ffmpeg 可能先创建空 `index.m3u8`，不能仅凭文件存在
/// 就认为可以播放（issue 015）。
fn playlist_has_segment(dir: &Path) -> bool {
    let Ok(text) = fs::read_to_string(dir.join("index.m3u8")) else {
        return false;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if Path::new(line).is_absolute() || line.contains("..") {
            continue;
        }
        let segment = dir.join(line);
        if let Ok(meta) = fs::metadata(&segment) {
            if meta.is_file() && meta.len() > 0 {
                return true;
            }
        }
    }
    false
}

/// VOD 播放列表是否已经完整生成，且至少一个分片可读。
pub fn slice_ready(dir: &Path) -> bool {
    fs::read_to_string(dir.join("index.m3u8"))
        .map(|text| text.contains("#EXT-X-ENDLIST") && playlist_has_segment(dir))
        .unwrap_or(false)
}

/// 确保本地文件已有可播放的 HLS；未完成时创建后台任务。
///
/// 返回值中的 `state == "done"` 表示可以直接播放。
pub fn ensure_slice(
    cfg: &Config,
    input: &Path,
    force: bool,
    transcode: bool,
    max_height: Option<u32>,
) -> JobResult<Arc<Task>> {
    if !input.is_file() {
        return Err(JobError::new(
            "file_not_found",
            format!("本地文件不存在: {}", input.display()),
        ));
    }

    let key = cache_key_for(input, transcode, max_height)
        .map_err(|e| JobError::new("file_unreadable", format!("无法读取文件元数据: {e}")))?;
    let out_dir = cfg.media_dir(&key);
    let canonical = fs::canonicalize(input).unwrap_or_else(|_| input.to_path_buf());

    if !force && slice_ready(&out_dir) {
        return Ok(Arc::new(Task::ready(&key, canonical)));
    }

    {
        let mut reg = lock(registry());
        prune_registry(&mut reg);
        if let Some(task) = reg
            .tasks
            .values()
            .find(|t| t.cache_key == key && t.is_active())
        {
            return Ok(task.clone());
        }
    }

    if !cfg.has_ffmpeg() {
        return Err(JobError::new(
            "ffmpeg_not_found",
            "未找到 ffmpeg；请把 ffmpeg 放到 ./libary、./bin 或 ./libary/bin，或设置 VIDEOPLAY_FFMPEG",
        ));
    }

    let task = {
        let mut reg = lock(registry());
        prune_registry(&mut reg);
        // 二次检查，避免并发请求重复创建；force 也必须复用正在写的任务，
        // 否则两个 ffmpeg 会同时写同一个输出目录（issue 008）。
        if let Some(task) = reg
            .tasks
            .values()
            .find(|t| t.cache_key == key && t.is_active())
        {
            return Ok(task.clone());
        }
        let id = format!("t{}", reg.next);
        reg.next += 1;
        let task = Arc::new(Task::new(
            id.clone(),
            canonical,
            out_dir.clone(),
            key.clone(),
        ));
        reg.tasks.insert(id, task.clone());
        task
    };

    let cfg = cfg.clone();
    let worker = task.clone();
    let spawned = thread::Builder::new()
        .name(format!("videoplay-slice-{}", worker.id))
        .spawn(move || run_slice(cfg, worker, transcode, max_height));

    if let Err(err) = spawned {
        task.set("failed", None, format!("无法创建切片线程: {err}"));
    }
    Ok(task)
}

fn run_slice(cfg: Config, task: Arc<Task>, transcode: bool, max_height: Option<u32>) {
    task.set("queued", None, "等待切片槽位…");
    let _slot = match acquire_slot(cfg.max_jobs, &task.cancel) {
        Some(slot) => slot,
        None => {
            task.set("stopped", None, "已停止");
            return;
        }
    };

    if let Err(err) = fs::create_dir_all(&task.out_dir) {
        task.set("failed", None, format!("无法创建输出目录: {err}"));
        return;
    }
    task.set("running", Some(0.0), "正在切片…");

    let duration = cfg
        .ffprobe
        .as_ref()
        .and_then(|probe| ffmpeg::probe_duration(probe, &task.input));

    // 只在源高度确实超过上限时缩放，避免把 480p 源放大成 720p。
    let scale_height = if transcode {
        max_height.and_then(|limit| {
            cfg.ffprobe
                .as_ref()
                .and_then(|probe| ffmpeg::probe_video_height(probe, &task.input))
                .filter(|height| *height > limit)
                .map(|_| limit)
        })
    } else {
        None
    };

    let log_path = task.out_dir.join("ffmpeg.log");
    let log = match File::create(&log_path) {
        Ok(file) => file,
        Err(err) => {
            task.set("failed", None, format!("无法创建日志文件: {err}"));
            return;
        }
    };

    let ffmpeg = match cfg.ffmpeg.as_ref() {
        Some(path) => path.clone(),
        None => {
            task.set("failed", None, "未找到 ffmpeg");
            return;
        }
    };

    // 默认流拷贝；显式要求转码时直接转 H.264/AAC。
    let mut cmd = ffmpeg::slice_command(
        &ffmpeg,
        cfg.ffmpeg_threads,
        &task.input,
        &task.out_dir,
        transcode,
        scale_height,
    );
    cmd.stdout(Stdio::piped()).stderr(Stdio::from(log));

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            task.set("failed", None, format!("无法启动 ffmpeg: {err}"));
            return;
        }
    };

    let reader = child.stdout.take().map(|stdout| {
        let task = task.clone();
        thread::spawn(move || {
            let mut lines = BufReader::new(stdout).lines();
            while let Some(Ok(line)) = lines.next() {
                if let Some(pct) = duration.and_then(|d| ffmpeg::progress_percent(&line, d)) {
                    task.set_progress(pct);
                }
            }
        })
    });

    let status = wait_with_cancel(&mut child, &task.cancel);
    if let Some(handle) = reader {
        let _ = handle.join();
    }

    match status {
        WaitOutcome::Cancelled => task.set("stopped", None, "已停止"),
        WaitOutcome::Exited(Ok(exit)) if exit.success() => {
            if slice_ready(&task.out_dir) {
                task.set("done", Some(100.0), "切片完成");
            } else {
                task.set("failed", None, "ffmpeg 已退出，但没有生成完整的播放列表");
            }
        }
        WaitOutcome::Exited(Ok(exit)) => {
            let tail = log_tail(&log_path);
            task.set(
                "failed",
                None,
                format!("ffmpeg 退出码 {}：{}", exit.code().unwrap_or(-1), tail),
            );
        }
        WaitOutcome::Exited(Err(err)) => {
            task.set("failed", None, format!("等待 ffmpeg 失败: {err}"));
        }
    }
}

pub fn task_view(id: &str) -> Option<Value> {
    lock(registry()).tasks.get(id).map(|task| task.view())
}

pub fn stop_task(id: &str) -> JobResult<Value> {
    let task = lock(registry())
        .tasks
        .get(id)
        .cloned()
        .ok_or_else(|| JobError::new("task_not_found", format!("任务不存在: {id}")))?;
    // 已完成/失败/已停止的任务没有后台线程再更新状态，不能再置 stopping。
    if !task.is_active() {
        return Ok(task.view());
    }
    task.cancel.store(true, Ordering::Relaxed);
    task.set("stopping", None, "正在停止…");
    Ok(task.view())
}

// ---------------------------------------------------------------------------
// RTMP 推流 / 拉流会话
// ---------------------------------------------------------------------------

pub struct SessionState {
    state: String,
    message: String,
    hls_ready: bool,
    restarts: u32,
    updated_ms: u128,
}

pub struct Session {
    id: String,
    app: String,
    stream: String,
    mode: String,
    src: Option<String>,
    bind: String,
    port: u16,
    rtmp_url: Option<String>,
    hls_url: String,
    out_dir: PathBuf,
    cancel: AtomicBool,
    state: Mutex<SessionState>,
}

impl Session {
    fn set(&self, state: &str, message: impl Into<String>) {
        let mut s = lock(&self.state);
        s.state = state.to_string();
        s.message = message.into();
        s.updated_ms = now_ms();
    }

    fn set_hls_ready(&self) {
        let mut s = lock(&self.state);
        if !s.hls_ready {
            s.hls_ready = true;
            s.updated_ms = now_ms();
        }
    }

    fn set_restarts(&self, restarts: u32) {
        let mut s = lock(&self.state);
        s.restarts = restarts;
        s.updated_ms = now_ms();
    }

    fn is_active(&self) -> bool {
        matches!(lock(&self.state).state.as_str(), "queued" | "running")
    }

    pub fn view(&self) -> Value {
        let s = lock(&self.state);
        json!({
            "id": self.id,
            "app": self.app,
            "stream": self.stream,
            "mode": self.mode,
            "src": self.src,
            "bind": self.bind,
            "port": self.port,
            "rtmp_url": self.rtmp_url,
            "hls_url": self.hls_url,
            "state": s.state,
            "message": s.message,
            "hls_ready": s.hls_ready,
            "restarts": s.restarts,
            "updated_at": s.updated_ms,
        })
    }
}

pub struct MediaRequest {
    pub app: String,
    pub stream: String,
    pub port: Option<u16>,
    pub mode: String,
    pub src: Option<String>,
}

pub fn start_media(cfg: &Config, req: MediaRequest) -> JobResult<Value> {
    if !crate::utils::config::is_safe_name(&req.app) {
        return Err(JobError::new(
            "invalid_app",
            "app 只能包含字母、数字、下划线或短横线",
        ));
    }
    if !crate::utils::config::is_safe_name(&req.stream) {
        return Err(JobError::new(
            "invalid_stream",
            "stream 只能包含字母、数字、下划线或短横线",
        ));
    }

    let port = req.port.unwrap_or(cfg.port);
    if port == 0 {
        return Err(JobError::new("invalid_port", "端口必须在 1..=65535"));
    }

    let mode = req.mode.to_ascii_lowercase();
    if mode != "push" && mode != "pull" {
        return Err(JobError::new("invalid_mode", "mode 只支持 push 或 pull"));
    }

    if mode == "pull" {
        let src = req
            .src
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| JobError::new("missing_src", "pull 模式需要 src"))?;
        let lower = src.to_ascii_lowercase();
        if !["rtsp://", "rtmp://", "http://", "https://"]
            .iter()
            .any(|scheme| lower.starts_with(scheme))
        {
            return Err(JobError::new(
                "invalid_src",
                "pull 的 src 必须是 rtsp/rtmp/http(s) 地址",
            ));
        }
    }

    if !cfg.has_ffmpeg() {
        return Err(JobError::new(
            "ffmpeg_not_found",
            "未找到 ffmpeg；请把 ffmpeg 放到 ./libary、./bin 或 ./libary/bin，或设置 VIDEOPLAY_FFMPEG",
        ));
    }

    let out_dir = cfg.live_dir(&req.app, &req.stream);
    if let Err(err) = fs::create_dir_all(&out_dir) {
        return Err(JobError::new(
            "io_error",
            format!("无法创建直播输出目录: {err}"),
        ));
    }

    let session = {
        let mut reg = lock(registry());
        prune_registry(&mut reg);

        if let Some(existing) = reg
            .sessions
            .values()
            .find(|s| s.app == req.app && s.stream == req.stream && s.is_active())
        {
            return Ok(existing.view());
        }
        if let Some(busy) = reg
            .sessions
            .values()
            .find(|s| s.mode == "push" && s.port == port && s.is_active())
        {
            return Err(JobError::new(
                "port_in_use",
                format!(
                    "端口 {port} 已被流 {}/{} 占用；ffmpeg 单进程只能接收一路推流",
                    busy.app, busy.stream
                ),
            ));
        }

        let id = format!("s{}", reg.next);
        reg.next += 1;

        let rtmp_url = (mode == "push").then(|| cfg.rtmp_publish_url(&req.app, &req.stream, port));

        let session = Arc::new(Session {
            id: id.clone(),
            app: req.app.clone(),
            stream: req.stream.clone(),
            mode: mode.clone(),
            src: req.src.clone(),
            bind: cfg.bind.clone(),
            port,
            rtmp_url,
            hls_url: Config::live_url(&req.app, &req.stream),
            out_dir: out_dir.clone(),
            cancel: AtomicBool::new(false),
            state: Mutex::new(SessionState {
                state: "queued".into(),
                message: "排队中".into(),
                hls_ready: false,
                restarts: 0,
                updated_ms: now_ms(),
            }),
        });
        reg.sessions.insert(id, session.clone());
        session
    };

    // 新一轮推流前清理旧播放列表和分片，避免播放器读到上一轮内容。
    clear_live_output(&out_dir);

    let cfg = cfg.clone();
    let worker = session.clone();
    let spawned = thread::Builder::new()
        .name(format!("videoplay-media-{}", worker.id))
        .spawn(move || run_session(cfg, worker));
    if let Err(err) = spawned {
        session.set("failed", format!("无法创建媒体线程: {err}"));
    }

    Ok(session.view())
}

fn clear_live_output(dir: &Path) {
    let _ = fs::remove_file(dir.join("index.m3u8"));
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_segment = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("seg-") && n.ends_with(".ts"));
            if is_segment {
                let _ = fs::remove_file(path);
            }
        }
    }
}

fn run_session(cfg: Config, session: Arc<Session>) {
    let Some(ffmpeg) = cfg.ffmpeg.clone() else {
        session.set("failed", "未找到 ffmpeg");
        return;
    };

    let log_path = session.out_dir.join("ffmpeg.log");
    let mut hls_seen = false;
    let mut attempt = 0u32;

    loop {
        // 每次尝试都追加日志，保留上一次失败原因。
        let log = match open_log(&log_path) {
            Ok(file) => file,
            Err(err) => {
                session.set("failed", format!("无法创建日志文件: {err}"));
                return;
            }
        };

        let mut cmd = if session.mode == "pull" {
            ffmpeg::pull_command(
                &ffmpeg,
                session.src.as_deref().unwrap_or(""),
                &session.out_dir,
            )
        } else {
            ffmpeg::rtmp_listen_command(
                &ffmpeg,
                &session.bind,
                session.port,
                &session.app,
                &session.stream,
                &session.out_dir,
            )
        };
        cmd.stdout(Stdio::piped()).stderr(Stdio::from(log));

        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                session.set("failed", format!("无法启动 ffmpeg: {err}"));
                return;
            }
        };

        session.set(
            "running",
            if session.mode == "pull" && attempt > 0 {
                format!("正在重连…（{attempt}/{MAX_PULL_RESTARTS}）")
            } else if session.mode == "pull" {
                "正在拉流…".to_string()
            } else {
                "等待推流…".to_string()
            },
        );

        // 必须持续排空 stdout，否则 `-progress` 输出会填满管道。
        let reader = child.stdout.take().map(|stdout| {
            thread::spawn(move || {
                let mut lines = BufReader::new(stdout).lines();
                for _ in lines.by_ref() {}
            })
        });

        let outcome = loop {
            if session.cancel.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                break WaitOutcome::Cancelled;
            }
            if !hls_seen && playlist_has_segment(&session.out_dir) {
                hls_seen = true;
                session.set_hls_ready();
                session.set(
                    "running",
                    if session.mode == "pull" {
                        "拉流中"
                    } else {
                        "推流接收中"
                    },
                );
            }
            match child.try_wait() {
                Ok(Some(status)) => break WaitOutcome::Exited(Ok(status)),
                Ok(None) => thread::sleep(POLL),
                Err(err) => break WaitOutcome::Exited(Err(err)),
            }
        };

        if let Some(handle) = reader {
            let _ = handle.join();
        }

        match outcome {
            WaitOutcome::Cancelled => {
                session.set("stopped", "已停止");
                return;
            }
            WaitOutcome::Exited(Ok(status)) if status.success() => {
                session.set("stopped", "媒体进程已结束");
                return;
            }
            WaitOutcome::Exited(Ok(status)) => {
                let can_retry = session.mode == "pull"
                    && !session.cancel.load(Ordering::Relaxed)
                    && attempt < MAX_PULL_RESTARTS;
                if can_retry {
                    attempt += 1;
                    session.set_restarts(attempt);
                    let delay = PULL_RESTART_DELAYS[(attempt - 1) as usize];
                    session.set(
                        "running",
                        format!(
                            "连接中断，{delay}s 后重连（{attempt}/{MAX_PULL_RESTARTS}）：{}",
                            log_tail(&log_path)
                        ),
                    );
                    if !sleep_interruptible(delay, &session.cancel) {
                        session.set("stopped", "已停止");
                        return;
                    }
                    continue;
                }
                session.set(
                    "failed",
                    format!(
                        "ffmpeg 退出码 {}：{}",
                        status.code().unwrap_or(-1),
                        log_tail(&log_path)
                    ),
                );
                return;
            }
            WaitOutcome::Exited(Err(err)) => {
                session.set("failed", format!("等待 ffmpeg 失败: {err}"));
                return;
            }
        }
    }
}

fn find_session(spec: &str) -> Option<Arc<Session>> {
    let reg = lock(registry());
    if let Some(session) = reg.sessions.get(spec) {
        return Some(session.clone());
    }

    // 也允许用 stream 名查询；优先活跃会话，否则取最近更新的一个。
    let mut candidates: Vec<Arc<Session>> = reg
        .sessions
        .values()
        .filter(|s| s.stream == spec)
        .cloned()
        .collect();
    candidates.sort_by_key(|s| lock(&s.state).updated_ms);
    candidates.pop()
}

pub fn media_view(spec: &str) -> Option<Value> {
    find_session(spec).map(|s| s.view())
}

pub fn stop_media(spec: &str) -> JobResult<Value> {
    let session = find_session(spec)
        .ok_or_else(|| JobError::new("media_not_found", format!("媒体会话不存在: {spec}")))?;
    // 已停止/失败的会话没有 supervisor 再更新状态，保持原状态返回。
    if !session.is_active() {
        return Ok(session.view());
    }
    session.cancel.store(true, Ordering::Relaxed);
    session.set("stopping", "正在停止…");
    Ok(session.view())
}

pub fn media_list() -> Value {
    let reg = lock(registry());
    let mut views: Vec<Value> = reg.sessions.values().map(|s| s.view()).collect();
    views.sort_by(|a, b| {
        a["id"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["id"].as_str().unwrap_or_default())
    });
    Value::Array(views)
}

// ---------------------------------------------------------------------------
// 子进程与日志
// ---------------------------------------------------------------------------

enum WaitOutcome {
    Cancelled,
    Exited(std::io::Result<std::process::ExitStatus>),
}

fn wait_with_cancel(child: &mut Child, cancel: &AtomicBool) -> WaitOutcome {
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return WaitOutcome::Cancelled;
        }
        match child.try_wait() {
            Ok(Some(status)) => return WaitOutcome::Exited(Ok(status)),
            Ok(None) => thread::sleep(POLL),
            Err(err) => return WaitOutcome::Exited(Err(err)),
        }
    }
}

/// 可被 `stop_media` 打断的退避等待；返回 `false` 表示期间收到停止请求。
fn sleep_interruptible(seconds: u64, cancel: &AtomicBool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        thread::sleep(POLL);
    }
    !cancel.load(Ordering::Relaxed)
}

fn log_tail(path: &Path) -> String {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return "（无 ffmpeg 日志）".into(),
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if len > LOG_TAIL_BYTES {
        let _ = file.seek(SeekFrom::End(-(LOG_TAIL_BYTES as i64)));
    }
    let mut buf = Vec::new();
    let _ = file.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    let tail: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .rev()
        .take(5)
        .collect();
    let joined = tail.into_iter().rev().collect::<Vec<_>>().join(" | ");
    let joined = if joined.is_empty() {
        "（无错误输出）".to_string()
    } else {
        joined
    };
    joined.chars().take(600).collect()
}

/// 打开日志文件（追加写入，保留历次重连日志）。
fn open_log(path: &Path) -> std::io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "videoplay-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_key_changes_with_content() {
        let dir = temp_dir("key");
        let file = dir.join("a.mp4");
        fs::write(&file, b"hello").unwrap();
        let first = cache_key_for(&file, false, None).unwrap();
        assert_eq!(first.len(), 16);
        assert_eq!(first, cache_key_for(&file, false, None).unwrap());
        assert_ne!(first, cache_key_for(&file, true, None).unwrap());
        assert_ne!(
            cache_key_for(&file, true, None).unwrap(),
            cache_key_for(&file, true, Some(720)).unwrap()
        );
        assert_ne!(
            cache_key_for(&file, true, Some(720)).unwrap(),
            cache_key_for(&file, true, Some(480)).unwrap()
        );
        // 流拷贝不受 max_height 影响。
        assert_eq!(
            cache_key_for(&file, false, Some(720)).unwrap(),
            cache_key_for(&file, false, None).unwrap()
        );

        fs::write(&file, b"hello world").unwrap();
        let second = cache_key_for(&file, false, None).unwrap();
        assert_ne!(first, second);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn slice_ready_requires_endlist_and_segment() {
        let dir = temp_dir("ready");
        fs::write(
            dir.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:6.0,\nseg-00000.ts\n",
        )
        .unwrap();
        assert!(!slice_ready(&dir));

        fs::write(
            dir.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:6.0,\nseg-00000.ts\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        assert!(!slice_ready(&dir)); // 分片缺失

        fs::write(dir.join("seg-00000.ts"), b"x").unwrap();
        assert!(slice_ready(&dir));

        fs::write(dir.join("seg-00000.ts"), b"").unwrap();
        assert!(!slice_ready(&dir)); // 空分片
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stop_finished_task_keeps_state() {
        let task = Arc::new(Task::new(
            "stop-done".into(),
            PathBuf::from("a"),
            PathBuf::new(),
            "k".into(),
        ));
        task.set("done", Some(100.0), "done");
        lock(registry())
            .tasks
            .insert("stop-done".into(), task.clone());

        let view = stop_task("stop-done").unwrap();
        assert_eq!(view["state"], json!("done"));
        assert_eq!(view["message"], json!("done"));

        lock(registry()).tasks.remove("stop-done");
    }

    #[test]
    fn prune_removes_expired_finished_entries() {
        let active = Arc::new(Task::new(
            "prune-active".into(),
            PathBuf::from("a"),
            PathBuf::new(),
            "k1".into(),
        ));
        active.set("running", None, "run");

        let expired = Arc::new(Task::new(
            "prune-expired".into(),
            PathBuf::from("b"),
            PathBuf::new(),
            "k2".into(),
        ));
        expired.set("done", Some(100.0), "done");
        {
            let mut state = lock(&expired.state);
            state.updated_ms = 0;
        }

        let recent = Arc::new(Task::new(
            "prune-recent".into(),
            PathBuf::from("c"),
            PathBuf::new(),
            "k3".into(),
        ));
        recent.set("failed", None, "failed");

        let mut reg = lock(registry());
        reg.tasks.insert("prune-active".into(), active);
        reg.tasks.insert("prune-expired".into(), expired);
        reg.tasks.insert("prune-recent".into(), recent);
        prune_registry(&mut reg);

        assert!(reg.tasks.contains_key("prune-active"));
        assert!(!reg.tasks.contains_key("prune-expired"));
        assert!(reg.tasks.contains_key("prune-recent"));

        reg.tasks.remove("prune-active");
        reg.tasks.remove("prune-recent");
    }

    #[test]
    fn force_reuses_active_task_for_same_key() {
        let dir = temp_dir("force");
        let cfg = Config {
            web_root: dir.join("web"),
            ffmpeg: None,
            ffprobe: None,
            bind: "127.0.0.1".into(),
            port: 1935,
            max_jobs: 2,
            ffmpeg_threads: 2,
            transcode_max_height: None,
        };
        let input = dir.join("a.mp4");
        fs::write(&input, b"not a real video").unwrap();
        let key = cache_key_for(&input, false, None).unwrap();
        let task = Arc::new(Task::new(
            "force-test".into(),
            input.clone(),
            cfg.media_dir(&key),
            key.clone(),
        ));
        task.set("running", Some(1.0), "正在切片…");
        lock(registry())
            .tasks
            .insert("force-test".into(), task.clone());

        let got = ensure_slice(&cfg, &input, true, false, None).unwrap();
        assert_eq!(got.id, "force-test");
        assert!(Arc::ptr_eq(&got, &task));

        lock(registry()).tasks.remove("force-test");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn ensure_slice_reports_missing_files_and_ffmpeg() {
        let dir = temp_dir("slice");
        let cfg = Config {
            web_root: dir.join("web"),
            ffmpeg: None,
            ffprobe: None,
            bind: "127.0.0.1".into(),
            port: 1935,
            max_jobs: 2,
            ffmpeg_threads: 2,
            transcode_max_height: None,
        };
        let missing = dir.join("missing.mp4");
        assert_eq!(
            ensure_slice(&cfg, &missing, false, false, None)
                .err()
                .unwrap()
                .code,
            "file_not_found"
        );

        let input = dir.join("a.mp4");
        fs::write(&input, b"not a real video").unwrap();
        assert_eq!(
            ensure_slice(&cfg, &input, false, false, None).err().unwrap().code,
            "ffmpeg_not_found"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn media_request_validation() {
        let dir = temp_dir("media");
        let cfg = Config {
            web_root: dir.join("web"),
            ffmpeg: None,
            ffprobe: None,
            bind: "127.0.0.1".into(),
            port: 1935,
            max_jobs: 2,
            ffmpeg_threads: 2,
            transcode_max_height: None,
        };
        let err = start_media(
            &cfg,
            MediaRequest {
                app: "live".into(),
                stream: "../x".into(),
                port: None,
                mode: "push".into(),
                src: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "invalid_stream");

        let err = start_media(
            &cfg,
            MediaRequest {
                app: "live".into(),
                stream: "cam".into(),
                port: None,
                mode: "push".into(),
                src: None,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "ffmpeg_not_found");
        let _ = fs::remove_dir_all(dir);
    }
}
