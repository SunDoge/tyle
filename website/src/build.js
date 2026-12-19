import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync, existsSync } from "node:fs";
import { dirname, join, normalize } from "node:path";
import { marked } from "marked";
import { landscape } from "./sky.js";

const repo = "https://github.com/SunDoge/tyle";
const read = (file) => readFileSync(file, "utf8");
const put = (file, contents) => {
  mkdirSync(dirname("dist/" + file), { recursive: true });
  writeFileSync("dist/" + file, contents);
};
const escape = (s) =>
  s.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;");
const icon = (name) =>
  read("node_modules/lucide-static/icons/" + name + ".svg").replace("<svg", '<svg aria-hidden="true"');
const logo = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" aria-hidden="true"><path fill="#ff995b" d="M5 3h27l-3 7H2z"/><path fill="#ff7046" d="M11 13h9l-6 16H5z"/></svg>`;
const pages = [
  ["开始使用", "start", "快速上手", "README.md"],
  ["开始使用", "cli", "安装与运行", "docs/cli.md"],
  ["开始使用", "tour", "语言导览", "docs/language-tour.md"],
  ["开始使用", "modules", "模块与依赖", "MODULES.md"],
  ["开始使用", "tools", "开发工具", "TOOLING.md"],
  ["参考手册", "language", "语言规范", "LANGUAGE.md"],
  ["参考手册", "embedding", "嵌入指南", "docs/embedding.md"],
  ["参考手册", "bindings", "Rust 绑定", "BINDINGS.md"],
  ["参考手册", "runtime", "运行时与安全", "RUNTIME.md"],
  ["参考手册", "ffi", "C 与 C++", "crates/ffi/README.md"],
  ["参考手册", "web", "WebAssembly", "web/README.md"],
  ["应用开发", "signals", "Signal", "SIGNALS.md"],
  ["应用开发", "gui", "Plico 桌面示例", "gui/README.md"],
  ["应用开发", "updates", "异步网络面板", "experiments/plico/UPDATES.md"],
  ["应用开发", "performance", "窗口性能", "experiments/plico/PANEL_WINDOW.md"],
  ["参与开发", "website", "网站开发", "website/README.md"],
  ["参与开发", "testing", "测试与验收", "docs/testing.md"],
  ["参与开发", "release", "版本说明", "RELEASE.md"],
  ["参与开发", "index", "全部文档", "docs/README.md"],
];
const url = (slug) => "/docs/" + slug + "/";
const link = new Map(pages.map(([, slug, , file]) => [file, url(slug)]));

const search = [];
const slugify = (text) =>
  text
    .toLowerCase()
    .replace(/[^\p{Letter}\p{Number}_ -]/gu, "")
    .replaceAll(" ", "-");
function render(file, title, href) {
  const toc = [],
    ids = new Set();
  const renderer = new marked.Renderer();
  renderer.heading = function ({ tokens, depth }) {
    const html = this.parser.parseInline(tokens);
    const name = html
      .replace(/<[^>]*>/g, "")
      .replaceAll("&lt;", "<")
      .replaceAll("&gt;", ">")
      .replaceAll("&amp;", "&");
    let id = slugify(name);
    while (ids.has(id)) id += "-1";
    ids.add(id);
    if (depth === 2) toc.push(`<a href="#${id}">${html}</a>`);
    search.push({ title, name, href: href + "#" + id });
    return `<h${depth} id="${id}">${html}</h${depth}>`;
  };
  const source = read("../" + file).replace(/(\]\(crates\/[\w-]+\/)\)(?=[\w-])/g, "$1");
  const body = marked.parse(source, {
    renderer,
    walkTokens(t) {
      if (!["link", "image"].includes(t.type) || t.href.startsWith("#") || /^https?:/.test(t.href))
        return;
      const [path, frag] = t.href.split("#");
      const target = normalize(join(dirname(file), path));
      if (target.startsWith("..") || !existsSync("../" + target))
        throw Error(file + " links to " + target);
      if (target === "README.md" && !frag) {
        t.href = "/";
        return;
      }
      if (t.type === "image") {
        put("images/" + target, readFileSync("../" + target));
        t.href = "/images/" + target;
      } else {
        t.href = (link.get(target) ?? repo + "/blob/main/" + target) + (frag ? "#" + frag : "");
      }
    },
  });
  return { body, toc };
}
function shell(title, area, content) {
  const nav = (name, href, label) =>
    `<a ${area === name ? 'aria-current="page"' : ""} href="${href}">${label}</a>`;
  return `<!doctype html><html lang="zh-CN"><head>
  <meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
  <title>${escape(title)} · Tyle</title><meta name="description" content="用 Rust 实现的静态强类型嵌入式脚本语言。在线运行 Tyle，阅读语言和宿主接口文档。">
  <link rel="icon" href="/tyle.svg"><link rel="stylesheet" href="/style.css"><script type="module" src="/site.js"></script></head>
  <body class="${area}"><header><div class="wrap bar">
  <a class="brand" href="/">${logo}Tyle</a>
  <nav>${nav("docs", url("start"), "文档")}${nav("reference", url("language"), "语言参考")}${nav("play", "/playground/", "Playground")}</nav>
  <button id="search" aria-label="搜索文档">${icon("search")}<span>搜索文档</span><kbd>⌘ K</kbd></button>
  <a class="github" href="${repo}" aria-label="GitHub"><svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 .7a11.5 11.5 0 0 0-3.64 22.41c.57.1.78-.25.78-.55v-2.14c-3.2.69-3.87-1.35-3.87-1.35-.52-1.32-1.27-1.67-1.27-1.67-1.04-.72.08-.7.08-.7 1.15.08 1.76 1.18 1.76 1.18 1.02 1.76 2.7 1.25 3.35.96.1-.74.4-1.25.73-1.54-2.55-.29-5.23-1.27-5.23-5.68 0-1.26.45-2.28 1.18-3.09-.12-.29-.51-1.46.12-3.05 0 0 .96-.31 3.16 1.18a10.8 10.8 0 0 1 5.76 0c2.2-1.49 3.16-1.18 3.16-1.18.63 1.59.24 2.76.12 3.05.73.81 1.18 1.83 1.18 3.09 0 4.42-2.69 5.39-5.25 5.67.41.36.78 1.06.78 2.14v3.13c0 .3.21.66.79.55A11.5 11.5 0 0 0 12 .7Z"/></svg></a>
  <button id="menu" aria-label="导航" aria-expanded="false">${icon("menu")}</button></div></header>
  <dialog><form method="dialog">${icon("search")}<input autofocus type="search" placeholder="搜索文档标题或章节" aria-label="搜索"><button aria-label="关闭">${icon("x")}</button></form><div id="matches"></div></dialog>
  ${content}<footer class="wrap"><a href="/" class="brand">${logo}Tyle</a><a href="${repo}/blob/main/LICENSE">Apache-2.0</a><a href="${repo}">GitHub ↗</a></footer></body></html>`;
}
function editor(full) {
  const files = ["sum", "types", "build", "validation", "constants"];
  return `<div class="bench" id="demo">
    <div class="tools">
    <select disabled id="sample" aria-label="示例" ${full ? "" : "hidden"}>${files.map((f) => `<option>${f}.tyl</option>`).join("")}</select>
    ${
      full
        ? `<label>Fuel <input id="fuel" inputmode="numeric" value="1000000" maxlength="20"></label>`
        : `<input type="hidden" id="fuel" value="1000000"><div class="tabs">${files
            .slice(0, 3)
            .map(
              (f, i) =>
                `<button data-file="${f}.tyl" aria-pressed="${!i}">${icon("file-code")}${f}.tyl</button>`,
            )
            .join("")}</div>`
    }
    <button id="reset" title="还原示例" aria-label="还原示例">${icon("rotate-ccw")}</button>
    <button id="check" ${full ? "" : "hidden"}>检查</button><button id="run">▶ Run</button>
    </div>
    <div class="panes"><div class="editor"><pre id="lines" aria-hidden="true"></pre><pre id="paint" aria-hidden="true"></pre>
    <textarea id="source" readonly spellcheck="false" wrap="off" autocapitalize="off" autocomplete="off" aria-label="Tyle 源码"></textarea></div>
    <aside aria-live="polite"><div class="output">${icon("terminal")}输出 <small id="time"></small></div>
    <pre id="value"></pre><span id="status">Loading…</span><button id="jump" hidden></button></aside></div>
    <div class="info"><span id="state">Loading WebAssembly</span><span id="position"></span><span>Ctrl / ⌘ + Enter 运行</span></div>
  </div><script type="module" src="/playground/app.js"></script>`;
}
export function build() {
  rmSync("dist", { recursive: true, force: true });
  search.length = 0;
  for (const file of [
    "app.js",
    "worker.js",
    "runtime",
    "sum.tyl",
    "types.tyl",
    "build.tyl",
    "validation.tyl",
    "constants.tyl",
  ]) {
    cpSync("../web/dist/" + file, "dist/playground/" + file, { recursive: true });
  }
  for (const f of ["style.css", "site.js"]) put(f, read("src/" + f));
  for (const f of ["space-grotesk", "jetbrains-mono"]) {
    const folder = "node_modules/@fontsource-variable/" + f + "/";
    put(f + ".woff2", readFileSync(folder + "files/" + f + "-latin-wght-normal.woff2"));
    put(f + "-LICENSE.txt", read(folder + "LICENSE"));
  }
  put("lucide-LICENSE.txt", read("node_modules/lucide-static/LICENSE"));
  put("tyle.svg", logo);
  put("sky.svg", landscape());
  const version = Bun.TOML.parse(read("../Cargo.toml")).workspace.package.version;
  put(
    "index.html",
    shell(
      "嵌入式脚本语言",
      "home",
      `
    <main><section class="sky"><div class="wrap intro">
    <h1>Tyle</h1><a class="version" href="/docs/release/">v${version}</a>
    <h2>静态强类型的嵌入式脚本语言</h2>
    <p>用 Rust 实现，为应用扩展、界面脚本和配置规则而设计。<br>宿主掌控权限、内存与执行预算。</p>
    <div class="buttons"><a class="primary" href="/docs/start/">快速开始 ${icon("arrow-right")}</a>
    <a href="/playground/">${icon("square-terminal")} 在线体验</a></div></div></section>
    <div class="wrap"><section class="try">${editor(false)}</section>
    <section class="paths">${[
      ["braces", "语言导览", "从类型值、模式匹配到错误传播。", "tour"],
      ["blocks", "Rust 互操作", "绑定宿主函数、结构体和异步任务。", "bindings"],
      ["box", "运行时与安全", "配置内存、指令预算和宿主权限。", "runtime"],
    ]
      .map(
        ([i, t, desc, h]) =>
          `<a href="/docs/${h}/">${icon(i)}<h3>${t} ${icon("arrow-up-right")}</h3><p>${desc}</p></a>`,
      )
      .join("")}</section></div></main>`,
    ),
  );
  put(
    "playground/index.html",
    shell("Playground", "play", `<main class="wrap"><h1>Playground</h1>${editor(true)}</main>`),
  );
  for (const [, slug, title, file] of pages) {
    const { body, toc } = render(file, title, url(slug));
    const side = pages
      .map(
        ([group, id, name], i) =>
          (group === pages[i - 1]?.[0] ? "" : "<b>" + group + "</b>") +
          `<a href="${url(id)}" ${id === slug ? 'aria-current="page"' : ""}>${name}</a>`,
      )
      .join("");
    put(
      "docs/" + slug + "/index.html",
      shell(
        title,
        slug === "language" ? "reference" : "docs",
        `
    <main class="wrap manual"><details class="side" open><summary>文档目录</summary>${side}</details>
    <article>${body}</article><div class="toc">${toc.length ? "<b>本页内容</b>" + toc.join("") : ""}</div></main>`,
      ),
    );
  }
  put("search.json", JSON.stringify(search));
  console.log("Tyle website · " + pages.length + " guides · dist/");
}
export async function compileWeb() {
  const result = Bun.spawn(["bash", "../web/build.sh"], { stdout: "inherit", stderr: "inherit" });
  if (await result.exited) throw Error("WebAssembly build failed");
}
if (import.meta.main) {
  await compileWeb();
  build();
}
