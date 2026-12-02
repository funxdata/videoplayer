/**
 * cyctron + videoplay_plugin 的前端调用封装。
 *
 * 调用链：本模块 --HTTP--> cyctron(/videoplay_plugin) --C ABI--> videoplay_plugin
 * 接口契约见 docs/plugin-api.md。
 */

export type PlayKind =
  | "hls"
  | "mp4"
  | "webm"
  | "ogg"
  | "flv"
  | "ts"
  | "unknown";

export type PlayState = "ready" | "preparing";

export type PlayDescriptor = {
  src: string;
  /** 切片准备中时为 null，准备完成后由插件返回 HLS URL。 */
  url: string | null;
  mime: string;
  kind: PlayKind;
  player: "videojs";
  state: PlayState;
  /** 返回的 url 是否由插件切片生成。 */
  sliced: boolean;
  /** true 表示当前是直通地址；大文件应改传服务器本地绝对路径。 */
  requires_local_path: boolean;
  task?: string;
  progress?: number | null;
  cache_key?: string;
  message?: string;
  poster?: string;
};

export type TaskView = {
  id: string;
  state: "queued" | "running" | "done" | "failed" | "stopped" | "stopping";
  progress: number | null;
  message: string;
  url: string | null;
  input: string;
  cache_key: string;
  updated_at: number;
};

export type MediaSession = {
  id: string;
  app: string;
  stream: string;
  mode: "push" | "pull";
  src: string | null;
  bind: string;
  port: number;
  rtmp_url: string | null;
  hls_url: string;
  state: "queued" | "running" | "stopped" | "failed" | "stopping";
  message: string;
  hls_ready: boolean;
  updated_at: number;
};

type PluginEnvelope<T> = {
  ok: boolean;
  method: string;
  interface: string;
  data?: T;
  error?: string;
  message?: string;
};

declare const videojs: any;

const PLUGIN_PATH = "/videoplay_plugin";
const VIDEO_ELEMENT_ID = "funx-video";

/** cyctron 基址；默认同源，可用 globalThis.CYCTRON_BASE 或 ?cyctron= 覆盖。 */
export function cyctronBase(): string {
  const globalBase =
    (globalThis as { CYCTRON_BASE?: string }).CYCTRON_BASE ?? "";
  let queryBase = "";
  try {
    queryBase = new URLSearchParams(location.search).get("cyctron") ?? "";
  } catch {
    // 非浏览器环境（测试）忽略。
  }
  return (queryBase || globalBase).replace(/\/+$/, "");
}

/**
 * cyctron 访问令牌（1.0.20+ 的 `-token` / `CYCTRON_TOKEN`）。
 *
 * 页面通过 `?token=` 或 `globalThis.CYCTRON_TOKEN` 提供；同源部署时可直接
 * 打开 `http://127.0.0.1:44944/?token=...`，代理部署时由 dev_server 注入。
 */
export function cyctronToken(): string {
  const globalToken =
    (globalThis as { CYCTRON_TOKEN?: string }).CYCTRON_TOKEN ?? "";
  let queryToken = "";
  try {
    queryToken = new URLSearchParams(location.search).get("token") ?? "";
  } catch {
    // 非浏览器环境（测试）忽略。
  }
  return queryToken || globalToken;
}

function withToken(url: string, token: string): string {
  const hashIndex = url.indexOf("#");
  const hash = hashIndex >= 0 ? url.slice(hashIndex) : "";
  const base = hashIndex >= 0 ? url.slice(0, hashIndex) : url;
  const separator = base.includes("?") ? "&" : "?";
  return `${base}${separator}token=${encodeURIComponent(token)}${hash}`;
}

/** 把插件返回的相对地址解析到 cyctron 基址（供 deno task view 跨端口调试）。 */
export function resolvePluginUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  // 外部绝对地址（远程 m3u8/mp4、CDN）不属于 cyctron，不能附上 token。
  if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("//")) return url;
  const base = cyctronBase();
  const resolved = base
    ? url.startsWith("/")
      ? `${base}${url}`
      : `${base}/${url}`
    : url;
  const token = cyctronToken();
  // HLS 分片由 Video.js 直接请求，无法附加请求头，只能把 token 放进 query。
  return token ? withToken(resolved, token) : resolved;
}

/** 调用插件接口；失败时抛出带可读 message 的 Error。 */
export async function callVideoplayPlugin<T>(
  symbol: string,
  payload?: unknown,
): Promise<T> {
  const headers: Record<string, string> = {
    "Content-Type": "application/json",
    "FFI-Symbol": symbol,
  };
  const token = cyctronToken();
  if (token) headers.Authorization = `Bearer ${token}`;

  const res = await fetch(`${cyctronBase()}${PLUGIN_PATH}`, {
    method: "POST",
    headers,
    body: payload === undefined ? undefined : JSON.stringify(payload),
  });

  const text = await res.text();
  let body: PluginEnvelope<T>;
  try {
    body = JSON.parse(text) as PluginEnvelope<T>;
  } catch {
    throw new Error(`cyctron 返回非 JSON（HTTP ${res.status}）`);
  }

  if (!res.ok) {
    throw new Error(`cyctron HTTP ${res.status}：${text.slice(0, 200)}`);
  }
  if (!body.ok || body.data === undefined) {
    throw new Error(body.message ?? body.error ?? "插件调用失败");
  }
  return body.data;
}

/** 请求播放描述（校验源并下发可播放 URL；本地文件会自动开始切片）。 */
export async function requestPlay(
  src: string,
  options: {
    poster?: string;
    mime?: string;
    transcode?: boolean;
    /** 转码时限制输出高度（如 720）；仅 transcode=true 时生效。 */
    maxHeight?: number;
  } = {},
): Promise<PlayDescriptor> {
  const { maxHeight, ...rest } = options;
  return callVideoplayPlugin<PlayDescriptor>("play", {
    src,
    ...rest,
    ...(maxHeight ? { max_height: maxHeight } : {}),
  });
}

/** 显式创建本地切片任务。 */
export async function prepare(
  path: string,
  options: {
    force?: boolean;
    transcode?: boolean;
    /** 转码时限制输出高度（如 720）；仅 transcode=true 时生效。 */
    maxHeight?: number;
  } = {},
): Promise<{
  task: string | null;
  state: string;
  progress: number | null;
  message: string;
  url: string | null;
  url_when_ready: string;
  cache_key: string;
}> {
  const { maxHeight, ...rest } = options;
  return callVideoplayPlugin("prepare", {
    path,
    ...rest,
    ...(maxHeight ? { max_height: maxHeight } : {}),
  });
}

export async function getTask(id: string): Promise<TaskView> {
  return callVideoplayPlugin<TaskView>("task", { id });
}

export async function stopTask(id: string): Promise<TaskView> {
  return callVideoplayPlugin<TaskView>("stop", { id });
}

/** 等待切片任务结束；失败/停止时抛出错误，`shouldStop` 命中时返回 null。 */
export async function waitForTask(
  id: string,
  onUpdate?: (task: TaskView) => void,
  timeoutMs = 30 * 60 * 1000,
  shouldStop?: () => boolean,
): Promise<TaskView | null> {
  const deadline = Date.now() + timeoutMs;
  let delay = 500;
  while (Date.now() < deadline) {
    if (shouldStop?.()) return null;
    const task = await getTask(id);
    onUpdate?.(task);
    if (task.state === "done") return task;
    if (task.state === "failed") throw new Error(`切片失败：${task.message}`);
    if (task.state === "stopped") throw new Error("切片已停止");
    await sleep(delay);
    // 低端机上每次 task 都会占用 cyctron 主线程；逐步退避到 1.5s。
    delay = Math.min(delay + 250, 1500);
  }
  if (shouldStop?.()) return null;
  throw new Error("切片超时");
}

/** 开始 RTMP 推流接收（mode=push）或 RTSP/RTMP 拉流（mode=pull）。 */
export async function startMedia(input: {
  stream: string;
  app?: string;
  port?: number;
  mode?: "push" | "pull";
  src?: string;
}): Promise<MediaSession> {
  return callVideoplayPlugin<MediaSession>("media_start", input);
}

export async function mediaStatus(spec: string): Promise<MediaSession> {
  return callVideoplayPlugin<MediaSession>("media_status", { id: spec });
}

export async function stopMedia(spec: string): Promise<MediaSession> {
  return callVideoplayPlugin<MediaSession>("media_stop", { id: spec });
}

/** 等待推流端接入并产出第一个 HLS 播放列表；`shouldStop` 命中时返回 null。 */
export async function waitForMediaReady(
  spec: string,
  onUpdate?: (session: MediaSession) => void,
  timeoutMs = 5 * 60 * 1000,
  shouldStop?: () => boolean,
): Promise<MediaSession | null> {
  const deadline = Date.now() + timeoutMs;
  let delay = 500;
  while (Date.now() < deadline) {
    if (shouldStop?.()) return null;
    const session = await mediaStatus(spec);
    onUpdate?.(session);
    if (session.state === "failed") throw new Error(`推流接收失败：${session.message}`);
    if (session.state === "stopped") throw new Error("推流接收已停止");
    if (session.hls_ready) return session;
    await sleep(delay);
    delay = Math.min(delay + 250, 1500);
  }
  if (shouldStop?.()) return null;
  throw new Error("等待推流超时");
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export type PlayerStatus = (text: string, kind?: "info" | "error") => void;

export type VideoPlayerHandle = {
  readonly player: any;
  /** 切换播放源；复用同一个 Video.js 实例，不重建 DOM。 */
  play(
    src: string,
    options?: {
      poster?: string;
      mime?: string;
      transcode?: boolean;
      /** 转码时限制输出高度（如 720）；仅 transcode=true 时生效。 */
      maxHeight?: number;
      onStatus?: PlayerStatus;
    },
  ): Promise<void>;
  dispose(): void;
};

/**
 * 粗略判断低配设备：核心数与内存都很小。
 *
 * 低配机上直接播放 1080p 高码率容易掉帧，页面据此默认启用 720p 转码。
 * `deviceMemory` 仅 Chromium 支持，缺失时只看核心数。
 */
export function isLowEndDevice(): boolean {
  const nav = navigator as Navigator & { deviceMemory?: number };
  const cores = nav.hardwareConcurrency;
  const memory = nav.deviceMemory;
  const lowCores = typeof cores === "number" && cores > 0 && cores <= 4;
  const lowMemory = typeof memory === "number" && memory > 0 && memory <= 4;
  if (typeof memory === "number" && memory > 0) return lowCores && lowMemory;
  return typeof cores === "number" && cores > 0 && cores <= 2;
}

/** 在 mount 内创建唯一的 Video.js 播放器。 */
export function createVideoPlayer(mount: HTMLElement): VideoPlayerHandle {
  const el = document.createElement("video");
  el.id = VIDEO_ELEMENT_ID;
  el.className = "video-js";
  el.setAttribute("controls", "");
  el.setAttribute("playsinline", "");
  el.setAttribute("preload", "metadata");
  mount.appendChild(el);

  const player = videojs(VIDEO_ELEMENT_ID, {
    fluid: true,
    autoplay: false,
    controls: true,
    preload: "metadata",
    html5: {
      vhs: {
        // 远程多码率 HLS 时按播放器尺寸选择 rendition，避免低端机拉高码率。
        limitRenditionByPlayerDimensions: true,
      },
    },
  });

  let sequence = 0;
  let activeStatus: PlayerStatus | undefined;

  const report = (text: string, kind?: "info" | "error") => {
    activeStatus?.(text, kind);
  };

  // 卡顿/失败时给出可见提示，而不是只留一个转圈的黑屏。
  player.on("waiting", () => report("缓冲中…"));
  player.on("stalled", () => report("网络停滞，正在等待分片…"));
  player.on("playing", () => report(""));
  player.on("error", () => {
    const error = player.error();
    report(`播放失败：${error?.message ?? "未知错误"}`, "error");
  });

  return {
    player,
    async play(src, options = {}) {
      const current = ++sequence;
      const onStatus = options.onStatus;
      activeStatus = onStatus;

      let descriptor = await requestPlay(src, {
        poster: options.poster,
        mime: options.mime,
        transcode: options.transcode,
        maxHeight: options.maxHeight,
      });

      while (descriptor.state === "preparing" && descriptor.task) {
        const percent =
          descriptor.progress == null ? "" : ` ${Math.round(descriptor.progress)}%`;
        onStatus?.(`正在切片${percent}…`);
        const task = await waitForTask(
          descriptor.task,
          (currentTask) => {
            const p = currentTask.progress == null ? "" : ` ${Math.round(currentTask.progress)}%`;
            onStatus?.(`正在切片${p}…`);
          },
          undefined,
          () => current !== sequence,
        );
        if (current !== sequence || task === null) return;
        descriptor = await requestPlay(src, {
          poster: options.poster,
          mime: options.mime,
          transcode: options.transcode,
          maxHeight: options.maxHeight,
        });
      }

      if (current !== sequence) return; // 期间又发起了新的切换
      const playable = resolvePluginUrl(descriptor.url);
      if (!playable) {
        throw new Error(descriptor.message ?? "插件没有返回播放地址");
      }

      // 先暂停旧源，避免低端机上旧解码器与新 HLS 源同时争用资源。
      player.pause();
      player.src({ src: playable, type: descriptor.mime });
      const poster = resolvePluginUrl(descriptor.poster);
      if (poster) player.poster(poster);

      const playback = player.play();
      if (playback && typeof playback.catch === "function") {
        playback.catch(() => {
          // 浏览器自动播放策略可能拒绝，交给用户点击 controls。
        });
      }
      onStatus?.("");
    },
    dispose() {
      sequence++;
      activeStatus = undefined;
      player.dispose();
    },
  };
}
