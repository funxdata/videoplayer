//! 后台任务：本地文件切片、RTMP 推流接收 / 拉流。
//!
//! cyctron 的 libary 调用同步运行在 mongoose 主线程，因此这里所有耗时操作都在
//! 独立线程里执行；插件内用 `OnceLock<Mutex<Registry>>` 保存跨调用的任务状态，
//! 依靠 cyctron 对 dlopen 句柄的缓存实现常驻。

use crate::config::Config;
use crate::ffmpeg;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const POLL: Duration = Duration::from_millis(200);
const LOG_TAIL_BYTES: u64 = 8192;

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

/// 由绝对路径 + 文件大小 + mtime 计算稳定的缓存键（FNV-1a 64）。
pub fn cache_key_for(input: &Path) -> std::io::Result<String> {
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

/// VOD 播放列表是否已经完整生成（ffmpeg 成功收尾会写 ENDLIST）。
pub fn slice_ready(dir: &Path) -> bool {
    fs::read_to_string(dir.join("index.m3u8"))
        .map(|text| text.contains("#EXT-X-ENDLIST"))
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
) -> JobResult<Arc<Task>> {
    if !input.is_file() {
        return Err(JobError::new(
            "file_not_found",
            format!("本地文件不存在: {}", input.display()),
        ));
    }

    let key = cache_key_for(input)
        .map_err(|e| JobError::new("file_unreadable", format!("无法读取文件元数据: {e}")))?;
    let out_dir = cfg.media_dir(&key);
    let canonical = fs::canonicalize(input).unwrap_or_else(|_| input.to_path_buf());

    if !force && slice_ready(&out_dir) {
        return Ok(Arc::new(Task::ready(&key, canonical)));
    }

    {
        let reg = lock(registry());
        if !force {
            if let Some(task) = reg
                .tasks
                .values()
                .find(|t| t.cache_key == key && t.is_active())
            {
                return Ok(task.clone());
            }
        }
    }

    if !cfg.has_ffmpeg() {
        return Err(JobError::new(
            "ffmpeg_not_found",
            "未找到 ffmpeg；请把 ffmpeg 放到 ./bin 或 ./libary/bin，或设置 VIDEOPLAY_FFMPEG",
        ));
    }

    let task = {
        let mut reg = lock(registry());
        // 二次检查，避免并发请求重复创建。
        if !force {
            if let Some(task) = reg
                .tasks
                .values()
                .find(|t| t.cache_key == key && t.is_active())
            {
                return Ok(task.clone());
            }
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
        .spawn(move || run_slice(cfg, worker, transcode));

    if let Err(err) = spawned {
        task.set("failed", None, format!("无法创建切片线程: {err}"));
    }
    Ok(task)
}

fn run_slice(cfg: Config, task: Arc<Task>, transcode: bool) {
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
    if !crate::config::is_safe_name(&req.app) {
        return Err(JobError::new(
            "invalid_app",
            "app 只能包含字母、数字、下划线或短横线",
        ));
    }
    if !crate::config::is_safe_name(&req.stream) {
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
            "未找到 ffmpeg；请把 ffmpeg 放到 ./bin 或 ./libary/bin，或设置 VIDEOPLAY_FFMPEG",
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
            .find(|s| s.port == port && s.is_active())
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
    let ffmpeg = match cfg.ffmpeg.as_ref() {
        Some(path) => path.clone(),
        None => {
            session.set("failed", "未找到 ffmpeg");
            return;
        }
    };

    let log_path = session.out_dir.join("ffmpeg.log");
    let log = match File::create(&log_path) {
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
        if session.mode == "pull" {
            "正在拉流…"
        } else {
            "等待推流…"
        },
    );

    // 必须持续排空 stdout，否则 `-progress` 输出会填满管道。
    let reader = child.stdout.take().map(|stdout| {
        thread::spawn(move || {
            let mut lines = BufReader::new(stdout).lines();
            for _ in lines.by_ref() {}
        })
    });

    let mut hls_seen = false;
    let outcome = loop {
        if session.cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            break WaitOutcome::Cancelled;
        }
        if !hls_seen && session.out_dir.join("index.m3u8").is_file() {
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
        WaitOutcome::Cancelled => session.set("stopped", "已停止"),
        WaitOutcome::Exited(Ok(status)) if status.success() => {
            session.set("stopped", "媒体进程已结束")
        }
        WaitOutcome::Exited(Ok(status)) => session.set(
            "failed",
            format!(
                "ffmpeg 退出码 {}：{}",
                status.code().unwrap_or(-1),
                log_tail(&log_path)
            ),
        ),
        WaitOutcome::Exited(Err(err)) => session.set("failed", format!("等待 ffmpeg 失败: {err}")),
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

/// 打开日志文件（供测试或未来扩展使用）。
#[allow(dead_code)]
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
        let first = cache_key_for(&file).unwrap();
        assert_eq!(first.len(), 16);
        assert_eq!(first, cache_key_for(&file).unwrap());

        fs::write(&file, b"hello world").unwrap();
        let second = cache_key_for(&file).unwrap();
        assert_ne!(first, second);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn slice_ready_requires_endlist() {
        let dir = temp_dir("ready");
        fs::write(dir.join("index.m3u8"), "#EXTM3U\n#EXT-X-VERSION:3\n").unwrap();
        assert!(!slice_ready(&dir));
        fs::write(
            dir.join("index.m3u8"),
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-ENDLIST\n",
        )
        .unwrap();
        assert!(slice_ready(&dir));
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
        };
        let missing = dir.join("missing.mp4");
        assert_eq!(
            ensure_slice(&cfg, &missing, false, false)
                .err()
                .unwrap()
                .code,
            "file_not_found"
        );

        let input = dir.join("a.mp4");
        fs::write(&input, b"not a real video").unwrap();
        assert_eq!(
            ensure_slice(&cfg, &input, false, false).err().unwrap().code,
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
