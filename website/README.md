# Tyle 网站

网站使用 Astro Starlight 和 Tailwind CSS，由 Bun 管理依赖，在仓库根目录用 Anvix 构建。首页和 Playground 复用 [Web 工作区](../web/README.md)的编译器、VM 和 Worker，源码在浏览器本地运行。[文档目录](../docs/README.md)和各篇 Markdown 仍是文档源。

## 准备环境

本地验证使用 Anvix 0.3.1、Bun 1.4.5、Rust 1.100.1、Bash 和与 `web/Cargo.toml` 匹配的 wasm-bindgen CLI。将 Bun 放在 PATH 内。Anvix 按 `website/bun.lock` 安装依赖。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.127
anvix check
anvix run //website:dev
```

浏览器打开 <http://127.0.0.1:4321/>。按 Ctrl 或 ⌘ 加 K 搜索标题和章节。编辑示例后按 Ctrl 或 ⌘ 加 Enter 运行。Astro 开发服务监听页面和样式变化。修改仓库 Markdown、Rust 或示例后重启开发服务。Pagefind 搜索需要正式构建，请用 preview 验证。

## 构建与测试

```sh
anvix build //website:build
anvix test //website:test
anvix run //website:preview
```

测试使用本机 Chrome 或 Chromium，可以用 `CHROME` 指定浏览器路径。测试会启动独立的临时 HTTP 服务，检查站内链接、手机布局、搜索、示例切换、错误定位和 fuel 限制。预览服务与开发服务默认使用相同端口，一次启动一个即可。

静态产物位于 `website/dist/`。将目录内容放到站点根路径，服务器需支持目录索引、ES 模块及 `application/wasm`。构建不上传文件。完整构建会先执行 `web/build.sh`，跨工作区的输入由构建步骤重新读取，Rust 编译复用 Cargo 缓存。

新增页面时，在 [src/guides.js](src/guides.js) 的 pages 列表登记分组、URL、标题和仓库相对路径。已登记的文档互链指向站内，源码链接指向 GitHub。

## 从本地部署到 Cloudflare

使用 [Cloudflare CLI](https://developers.cloudflare.com/cf/get-started/) 和 Workers Static Assets。需要 Node.js LTS。首次安装并登录目标账户后，在仓库根目录预演。

```sh
npm install --global cf
cf auth login
cf auth whoami
anvix run //website:deploy -- --dry-run
```

Anvix 先在本地构建，再由 `cf deploy dist` 打包静态文件。预演不会上传。目标域名为 [tyle.naiwa.dev](https://tyle.naiwa.dev)，由 [cloudflare.config.ts](cloudflare.config.ts) 指定。Worker 名为 `tyle-website`，可在 `website/.cloudflare/output/v1/workers/default/worker.config.json` 中核对。确认账户和同名 Worker 可以更新后执行发布。

```sh
anvix run //website:deploy
```

发布命令会重新构建当前工作区，包含尚未提交的修改。无需连接 Git 或在云端安装 Rust。此命令会创建或更新 Worker，已有的 Pages 项目不会随之更新。
