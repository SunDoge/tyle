import { watch } from "node:fs";
import { resolve, sep } from "node:path";
import { build, compileWeb } from "./build.js";

export function serve(port) {
  const root = resolve("dist");
  return Bun.serve({
    hostname: "127.0.0.1",
    port,
    async fetch(req) {
      let path;
      try {
        path = decodeURIComponent(new URL(req.url).pathname);
      } catch {
        return new Response("Invalid path", { status: 400 });
      }
      if (!path.endsWith("/") && !path.includes(".")) {
        const url = new URL(req.url);
        url.pathname += "/";
        return Response.redirect(url, 308);
      }
      const file = resolve(root, "." + path + (path.endsWith("/") ? "index.html" : ""));
      if (!file.startsWith(root + sep) || file.includes("\0"))
        return new Response(null, { status: 400 });
      const data = Bun.file(file);
      if (!(await data.exists())) return new Response("Not found", { status: 404 });
      return new Response(data, { headers: { "Cache-Control": "no-cache" } });
    },
  });
}
if (import.meta.main) {
  if (process.argv.includes("--dev")) {
    await compileWeb();
    build();
    let timer;
    for (const dir of [
      "src",
      ".",
      "../docs",
      "..",
      "../experiments/plico",
      "../web",
      "../web/playground",
      "../examples",
      "../gui",
      "../crates/ffi",
    ]) {
      watch(dir, (_, name) => {
        if (!name?.match(/\.(js|css|md|html|tyl)$/)) return;
        clearTimeout(timer);
        timer = setTimeout(async () => {
          try {
            if (dir === "../web/playground" || dir === "../examples") await compileWeb();
            build();
          } catch (e) {
            console.error(e);
          }
        }, 150);
      });
    }
  }
  console.log("Tyle website", serve(Number(process.env.PORT || 4321)).url.href);
}
