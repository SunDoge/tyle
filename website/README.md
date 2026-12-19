# Tyle 网站

在仓库根目录用 Anvix 构建。首页和 Playground 复用 [Web 工作区](../web/README.md)的编译器、VM 和 Worker，源码在浏览器本地运行。[文档目录](../docs/README.md)和各篇 Markdown 仍是文档源。

## 准备环境

本地验证使用 Anvix 0.3.1、Bun 1.4.5、Rust 1.100.1、Bash 和与 `web/Cargo.toml` 匹配的 wasm-bindgen CLI。将 Bun 放在 PATH 内。Anvix 按 `website/bun.lock` 安装依赖。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.127
anvix check
anvix run //website:dev
```

浏览器打开 <http://127.0.0.1:4321/>。按 Ctrl 或 ⌘ 加 K 搜索标题和章节。编辑示例后按 Ctrl 或 ⌘ 加 Enter 运行。开发服务监听文档和页面资源变化，重新生成后刷新浏览器。修改 Rust、构建规则或生成器后重启服务。

## 构建与测试

```sh
anvix build //website:build
anvix test //website:test
anvix run //website:preview
```

测试使用本机 Chrome 或 Chromium，可以用 `CHROME` 指定浏览器路径。测试会启动独立的临时 HTTP 服务，检查站内链接、手机布局、搜索、示例切换、错误定位和 fuel 限制。预览服务与开发服务默认使用相同端口，一次启动一个即可。

静态产物位于 `website/dist/`。将目录内容放到站点根路径，服务器需支持目录索引、ES 模块及 `application/wasm`。构建不上传文件。完整构建会先执行 `web/build.sh`，跨工作区的输入由构建步骤重新读取，Rust 编译复用 Cargo 缓存。

新增页面时，在 [src/build.js](src/build.js) 的 pages 列表登记分组、URL、标题和仓库相对路径。已登记的文档互链指向站内，源码链接指向 GitHub。
