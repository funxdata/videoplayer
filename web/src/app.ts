import {
  createVideoPlayer,
  isLowEndDevice,
  startMedia,
  stopMedia,
  waitForMediaReady,
} from "./videoplay/play.ts";

const mount = document.getElementById("app");
const status = document.getElementById("status");

function setStatus(text: string, kind: "info" | "error" = "info"): void {
  if (!status) return;
  status.textContent = text;
  status.dataset.kind = kind;
  status.style.display = text ? "block" : "none";
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  return String(error);
}

if (mount) {
  mount.innerHTML = `
    <section class="vp-controls">
      <div class="vp-row">
        <label for="vp-src">播放源</label>
        <input id="vp-src" type="text" spellcheck="false"
          placeholder="URL、站内路径或本地绝对路径，例如 D:\\video\\a.mp4" />
        <button id="vp-play" type="button">播放</button>
        <label class="vp-check" for="vp-transcode">
          <input id="vp-transcode" type="checkbox" /> 转码为 H.264/AAC
        </label>
        <label class="vp-check" for="vp-lowend">
          <input id="vp-lowend" type="checkbox" /> 低配模式（720p）
        </label>
      </div>
      <div class="vp-row">
        <label for="vp-stream">RTMP 推流</label>
        <input id="vp-stream" type="text" value="demo" spellcheck="false"
          placeholder="流名称" />
        <button id="vp-rtmp-start" type="button">开始接收</button>
        <button id="vp-rtmp-stop" type="button" disabled>停止</button>
      </div>
      <p class="vp-hint" id="vp-push-info"></p>
    </section>
    <div id="vp-player"></div>
  `;

  const srcInput = document.getElementById("vp-src") as HTMLInputElement;
  const streamInput = document.getElementById("vp-stream") as HTMLInputElement;
  const transcodeInput = document.getElementById("vp-transcode") as HTMLInputElement;
  const lowEndInput = document.getElementById("vp-lowend") as HTMLInputElement;
  const playButton = document.getElementById("vp-play") as HTMLButtonElement;
  const startButton = document.getElementById("vp-rtmp-start") as HTMLButtonElement;
  const stopButton = document.getElementById("vp-rtmp-stop") as HTMLButtonElement;
  const pushInfo = document.getElementById("vp-push-info") as HTMLParagraphElement;
  const playerMount = document.getElementById("vp-player") as HTMLElement;

  const player = createVideoPlayer(playerMount);

  let activeSession: string | null = null;
  let sessionSeq = 0;

  async function play(src: string): Promise<void> {
    if (!src) {
      setStatus("请输入播放源", "error");
      return;
    }
    try {
      setStatus("正在通过 cyctron 请求 videoplay_plugin…");
      const lowEnd = lowEndInput.checked;
      await player.play(src, {
        transcode: transcodeInput.checked || lowEnd,
        maxHeight: lowEnd ? 720 : undefined,
        onStatus: (text, kind) => {
          if (text) setStatus(text, kind);
        },
      });
      setStatus("");
    } catch (error) {
      setStatus(errorText(error), "error");
    }
  }

  playButton.addEventListener("click", () => void play(srcInput.value.trim()));
  srcInput.addEventListener("keydown", (event) => {
    if (event.key === "Enter") void play(srcInput.value.trim());
  });

  startButton.addEventListener("click", async () => {
    const stream = streamInput.value.trim();
    if (!stream) {
      setStatus("请输入流名称", "error");
      return;
    }

    const seq = ++sessionSeq;

    if (activeSession) {
      try {
        await stopMedia(activeSession);
      } catch {
        // 旧会话可能已经结束，忽略。
      }
      activeSession = null;
    }

    try {
      setStatus("正在启动 RTMP 接收…");
      const session = await startMedia({ stream, mode: "push" });
      if (seq !== sessionSeq) return;

      activeSession = session.stream;
      stopButton.disabled = false;
      pushInfo.textContent = session.rtmp_url
        ? `推流地址：${session.rtmp_url}　HLS：${session.hls_url}`
        : `HLS：${session.hls_url}`;
      setStatus(`等待推流：${session.rtmp_url ?? session.stream}`);

      const ready = await waitForMediaReady(
        session.stream,
        (current) => {
          if (seq !== sessionSeq) return;
          setStatus(
            current.hls_ready
              ? "已收到流，准备播放…"
              : `等待推流（${current.state}）…`,
          );
        },
        undefined,
        () => seq !== sessionSeq,
      );
      if (seq !== sessionSeq || ready === null) return;

      await play(ready.hls_url);
    } catch (error) {
      if (seq === sessionSeq) setStatus(errorText(error), "error");
    }
  });

  stopButton.addEventListener("click", async () => {
    if (!activeSession) return;
    sessionSeq++;
    const spec = activeSession;
    activeSession = null;

    try {
      await stopMedia(spec);
      setStatus("已停止 RTMP 推流接收");
    } catch (error) {
      setStatus(errorText(error), "error");
    }

    stopButton.disabled = true;
    pushInfo.textContent = "";
  });

  window.addEventListener("beforeunload", () => player.dispose());

  const params = new URLSearchParams(location.search);
  const initial = params.get("src")?.trim() ?? "";
  if (params.get("transcode") === "1") transcodeInput.checked = true;
  const lowEndParam = params.get("lowend");
  lowEndInput.checked = lowEndParam === null ? isLowEndDevice() : lowEndParam === "1";
  if (initial) {
    srcInput.value = initial;
    void play(initial);
  } else {
    setStatus(
      lowEndInput.checked
        ? "已启用低配模式：本地文件将转码为 720p HLS 后再播放；也可取消勾选后重试。请输入播放源，或通过 ?src=<视频地址> 指定。"
        : "请输入播放源，或通过 ?src=<视频地址> 指定；本地文件会先由插件切片为 HLS。",
    );
  }
}
