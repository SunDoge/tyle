# Tyle Web

同一份 Rust 编译器、验证器和寄存器 VM 在浏览器或 Node.js 中运行。源码在本地编译为 Tyle 指令。CLI 的 Wasm 后端另行维护。

## 本地体验

在仓库根目录运行以下命令。Web 使用独立的 Cargo 工作区，普通 CLI 构建无需安装这些工具。

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked wasm-bindgen-cli --version 0.2.127
./web/build.sh
node --test web/tests/runtime.mjs
python3 -m http.server 8723 --bind 127.0.0.1 --directory web/dist
```

访问 <http://127.0.0.1:8723/>。也可以将整个 `web/dist/` 部署到支持 ESM 和 `application/wasm` 的静态服务器。请通过 HTTP(S) 加载页面。

网页编辑器默认每次运行使用 100,000,000 fuel。可从 Fuel 下拉列表选择常用预算，或输入 0 到 18446744073709551615 的十进制整数。同一站点的首页和 Playground 共享浏览器本地设置，点击“默认”恢复。禁用本地存储时设置只在当前页面生效。此设置不改变下方 SDK 的默认值。

浏览器在 Worker 内执行检查和运行，保留最近一次编译结果。编辑后按 Ctrl / ⌘ + Enter 运行。点击错误位置选中源码。Stop 或 5 秒超时会销毁并重启 Worker。右侧时间为 Worker 内本次操作的耗时，包含首次编译或源码变化后的重新编译，不含 Wasm 下载和页面渲染。每个示例的编辑仅保留至页面刷新。

保持服务器运行，在另一终端执行可选的 Chrome 测试。已有 Chrome 时可跳过浏览器安装并设置环境变量 `CHROME` 指向可执行文件。

```sh
npm install --prefix web --no-save --package-lock=false playwright
web/node_modules/.bin/playwright install chromium
node web/tests/browser.cjs
```

## JavaScript / TypeScript

构建后直接导入，或运行 `(cd web/dist/runtime && npm pack --pack-destination ../../target)` 生成可本地安装的 `@tyle/runtime` 包。保持 Wasm 与 JS 文件相邻。

```js
import { createTyle, TyleError } from "./web/dist/runtime/index.js";

const tyle = await createTyle();
tyle.check("fn plus(n: i64) -> i64 { n + 1 }");
console.log(tyle.run("fn main() -> bool { true }"));
const program = tyle.compile("fn main() -> i64 { 9007199254740993 }");
try {
    console.log(program.run({ fuel: 100 }).value); // 9007199254740993n
    console.log(program.run().value);
} catch (error) {
    if (!(error instanceof TyleError)) throw error;
    console.error(error.code, error.message, error.line, error.column);
} finally {
    program.dispose();
}
```

初始化后 API 同步执行。check 可以检查无入口的库，compile 和 run 需要无参 main。编译结果复用模块和工作区，单次运行重新建堆。默认 fuel 为 1,000,000，接受非负安全整数或 u64 范围的 bigint。错误的 start/end 为 UTF-8 字节偏移，from/to 为 JS UTF-16 偏移，均左闭右开。行和 Unicode 字符列从 1 起算。

SDK 默认关闭脚本输出。按需传入 `tyle.run('fn main(){println("hello");}', { stdout: text => console.log(text) })`，也可以单独提供 `stderr`。每次运行每条流最多 64 KiB，超限触发 T015。执行完成或脚本 Trap 后，依次将非空的 stdout 和 stderr 各交给对应回调一次，保留换行，不保留两条流之间的交错顺序。Playground 默认启用两条流。

返回值为 `{ type, value }`。i64、u64 返回 bigint，其他数字返回 number，bool 返回 boolean，str、atom 和 type 返回字符串，bytes 返回 Uint8Array，void 返回 null。其他对象直接返回时报 W001，可先在脚本中用 json::encode 转换为字符串。

## 边界

支持单文件源码，最多 1 MiB，调用栈 128 帧。脚本没有文件、网络或 JS 回调权限。fuel 仅限制 VM 指令。SDK 自身不提供超时或进程内存隔离，建议宿主在独立 Worker 或受限进程中处理外部输入，并在 Wasm 异常后销毁实例。浏览器的停止和超时由 Playground 提供，仍需考虑编译器资源耗尽和整个页面的内存上限。
