// 本地开发服务器：静态资源 + 反向代理到 cyctron。
//
// `deno task view` 用它替代 toolkit 的静态服务器，原因：
// 1. cyctron 1.0.20+ 默认只接受 loopback Host/Origin，toolkit 固定监听
//    局域网 IP，页面 Origin 不是 loopback，会返回 403；
// 2. HLS 的 /media、/live 与插件 /videoplay_plugin 需要和页面同源。
//
// 如果 cyctron 以 `-token`（或 CYCTRON_TOKEN）启动，这里可用同名环境变量
// 注入鉴权；页面自己带 `?token=` 时优先使用页面参数。
//
// 用法：
//   deno task view
//   HOST=0.0.0.0 PORT=8864 CYCTRON_BASE=http://127.0.0.1:44944 deno task view
//   CYCTRON_TOKEN=secret deno task view

const ROOT = new URL("./", import.meta.url);
const HOST = Deno.env.get("HOST") ?? "127.0.0.1";
const PORT = Number(Deno.env.get("PORT") ?? "8864");
const CYCTRON_BASE = (Deno.env.get("CYCTRON_BASE") ?? "http://127.0.0.1:44944")
  .replace(/\/+$/, "");
const CYCTRON_TOKEN = Deno.env.get("CYCTRON_TOKEN") ?? "";

const PROXY_PREFIXES = ["/videoplay_plugin", "/media/", "/live/"];

const MIME: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".ico": "image/x-icon",
  ".m3u8": "application/vnd.apple.mpegurl",
  ".ts": "video/mp2t",
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".flv": "video/x-flv",
};

function extname(pathname: string): string {
  const name = pathname.split("/").pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot).toLowerCase() : "";
}

function isProxyPath(pathname: string): boolean {
  return PROXY_PREFIXES.some((prefix) =>
    prefix.endsWith("/") ? pathname.startsWith(prefix) : pathname === prefix
  );
}

async function proxy(req: Request, url: URL): Promise<Response> {
  const target = new URL(url.pathname + url.search, CYCTRON_BASE);
  const headers = new Headers(req.headers);
  // Host 必须是 cyctron 自身；Origin 统一改写为 loopback，避免 view 使用局域网 IP 时被 403。
  headers.delete("host");
  if (headers.has("origin")) headers.set("origin", "http://127.0.0.1:8864");
  headers.delete("referer");
  // 页面未自带 token 时使用服务端配置；cyctron 也接受 query token（已随 URL 透传）。
  if (
    CYCTRON_TOKEN && !headers.has("authorization") &&
    !headers.has("x-cyctron-token")
  ) {
    headers.set("authorization", `Bearer ${CYCTRON_TOKEN}`);
  }

  try {
    const upstream = await fetch(target, {
      method: req.method,
      headers,
      body: req.body,
      redirect: "manual",
    });
    return new Response(upstream.body, {
      status: upstream.status,
      statusText: upstream.statusText,
      headers: upstream.headers,
    });
  } catch (error) {
    console.error("[proxy]", target.href, error);
    return new Response(
      JSON.stringify({
        error: 502,
        message: `无法连接 cyctron（${CYCTRON_BASE}）：${error}`,
      }),
      {
        status: 502,
        headers: {
          "Content-Type": "application/json; charset=utf-8",
          "Access-Control-Allow-Origin": "*",
        },
      },
    );
  }
}

async function serveStatic(url: URL): Promise<Response> {
  let pathname = decodeURIComponent(url.pathname);
  if (pathname === "/" || pathname === "") pathname = "/index.html";
  if (pathname.includes("..")) return new Response("Forbidden", { status: 403 });

  const relative = pathname.replace(/^\/+/, "");
  const fileUrl = new URL(relative, ROOT);

  try {
    const data = await Deno.readFile(fileUrl);
    return new Response(data, {
      headers: {
        "Content-Type": MIME[extname(pathname)] ?? "application/octet-stream",
        "Cache-Control": "no-store",
      },
    });
  } catch {
    // 无后缀路径回退到 index.html（单页应用）。
    if (!extname(pathname)) {
      try {
        const html = await Deno.readFile(new URL("index.html", ROOT));
        return new Response(html, {
          headers: { "Content-Type": MIME[".html"], "Cache-Control": "no-store" },
        });
      } catch {
        // fallthrough
      }
    }
    return new Response("Not found", { status: 404 });
  }
}

Deno.serve({ hostname: HOST, port: PORT }, async (req) => {
  const url = new URL(req.url);
  if (isProxyPath(url.pathname)) return await proxy(req, url);
  return await serveStatic(url);
});

console.log(`videoplayer view: http://${HOST}:${PORT}/`);
console.log(`cyctron proxy:    ${CYCTRON_BASE}`);
