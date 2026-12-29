# Tyle 多文件模块与 Git 依赖

`tyle check .` 和 `tyle run .` 编译目录项目。传入文件路径仍按单文件处理。可运行的本地项目见 [examples/project](../examples/project)，执行 `cargo run -q -p tyle-cli -- run examples/project` 得到 42。

项目支持包间 `pub type`、`pub const`、`pub fn`、`pub struct`、`pub enum`、`pub interface` 和 `pub opaque`。结构体字段和固有方法分别写 pub。枚举变体跟随枚举可见性。导入依赖包不会将其中的函数加入根包的强类型宿主导出表。签名检查和字段访问检查见[项目测试](../crates/compiler/tests/project.rs)。私有字段属于源码访问规则，不适合存放依靠字段隐藏保护的秘密。反射和 JSON 仍会处理结构体字段。

## 宿主提供只读源码树

Rust 宿主可以使用 `tyle::vfs`（默认 compiler 功能）或 `tyle_compiler::vfs`。以下示例在内存中编译两个文件。

```rust
use tyle::{Host, vfs::MemoryFs};

fn run() -> Result<i64, Box<dyn std::error::Error>> {
    let fs = MemoryFs::new();
    fs.insert("app.tyl", r#"
        import "local/lib/math";
        pub fn answer() -> i64 { math::twice(21) }
    "#)?;
    fs.insert("lib/math.tyl", "pub fn twice(n: i64) -> i64 { n + n }")?;
    let mut app = Host::new().vfs(fs).load_file("app.tyl")?;
    Ok(app.call("answer", ())?)
}
```

- `Project::compile_vfs(&fs, "app.tyl", true)` 要求 main。传 false 可编译库。用 `project.locate(diagnostic.span)` 取原始文件名、内容和局部字节区间。注册过扩展时用 `extension::Compiler::compile_vfs(&fs, "app.tyl")`，返回模块和扩展产物。
- 入口传文件名时只读取该文件及其依赖。传目录名或根目录 `"."` 时按路径排序，读取该目录直接包含的所有 `.tyl` 文件。导入 `local/lib/math` 或 `lib/math` 时从 VFS 根查找 `lib/math/` 包，路径不存在才尝试 `lib/math.tyl`。目录存在但为空时会报错。此适配器不读取清单、不解析 Git 依赖。需要其他解析策略时可继续实现 `Loader`。
- 路径是以 `/` 分隔的 UTF-8 相对路径，拒绝绝对路径、反斜杠、冒号、控制字符、空段及路径内的 `.`、`..`。Unix 和 Windows 上可用 `OsFs::new(root)?` 打开限定目录。磁盘读取拒绝检测到的符号链接和非常规文件，目录枚举跳过这些条目，最多返回 16384 项。
- 编辑器可用 `OverlayFs::new(edits.clone(), OsFs::new(root)?)`。上层同名文件优先，目录按名称合并，仅在上层路径不存在时回退。调用 `edits.remove("app.tyl")?` 后重新编译即可看到磁盘版本。内存文件按打开时的内容读取，整个项目没有原子快照。一次编译期间需由宿主协调多文件变更。
- 自定义 `Vfs` 实现提供 `open`、`metadata` 和 `read_dir`。编译器对流式输入限制读取量。默认 `read` 也受 1 MiB 限制。VFS 只供编译阶段使用，脚本不会因此获得运行时文件访问权限。请将源码根限制在允许导入的文件范围内。

## 最小项目

```text
demo/
  tyle.toml
  tyle.lock
  main.tyl
  layout/
    size.tyl
```

`tyle.toml` 声明模块身份和直接依赖。示例仓库名仅用于说明。

```toml
[package]
name = "git.example.com/team/demo"

[dependencies]
ui = { git = "https://git.example.com/team/toolkit.git", tag = "v1.2.0", package = "packages/ui" }
math = { git = "https://git.example.com/team/toolkit.git", tag = "v1.2.0", package = "packages/math" }
```

### 从 Git 仓库选择包

`package` 是可选的仓库根相对目录。省略时选择根包。上例中 `ui` 和 `math` 分别指向同一提交中的两个包。仓库根目录的 `tyle.toml` 统一声明模块身份和依赖，子目录不需要单独的清单。

| 源码 | 仓库中的包目录 |
| --- | --- |
| `import "ui";` | `packages/ui` |
| `import "ui/widgets" as controls;` | `packages/ui/widgets` |
| `import "math";` | `packages/math` |

- 路径用 `/` 分隔，每段是一个合法的 Tyle 标识符。拒绝绝对路径、空段、`.`、`..` 和符号链接。所选目录必须存在且直接包含至少一个 `.tyl` 文件。选择失败时报告依赖别名、提交和目录，不回退到根包。
- 同一仓库同一提交共用缓存。锁文件分别记录每条依赖的别名和所选目录。仅修改 `package` 时沿用已锁定的提交并重新校验目录。类型身份按仓库内的完整包路径计算，同一包换别名不会产生新类型。
- 选择包只改变调用方的导入起点。依赖内部的 `local` 仍指向它自己的仓库根。编译时只加载入口及其实际引用的包。

### 调用示例

`layout/size.tyl` 导出一个函数。

```tyle
pub fn width() -> i64 { return 320; }
```

`main.tyl` 中的模块导入在所在文件生效。

```tyle
import "local/layout";
import "ui/widgets" as controls;

fn main() -> i64 {
    return controls::fit(layout::width());
}
```

### 选择性导入

在项目中，SDK 可以用 `pub type BuildResult = Result<void, str>;` 导出透明别名。别名的目标类型也必须公开。调用方可按名称导入，并用 `as` 指定文件内的名字。

```tyle
import "sdk/build"::{BuildResult, build as run_build};

pub fn configure() -> BuildResult {
    run_build()?;
    .Ok(void {})
}
```

选择列表至少包含一个公开成员，允许尾逗号。选择性导入只绑定列出的名字，不额外绑定包名。私有成员、未知成员和重复绑定即使未使用也会在编译时报错。源码裁剪时，若保留了一条选择性导入，会同时保留列表中声明的函数，确保整条导入可重新解析。

## 名称与边界

- 一个 Git 仓库根对应一个模块，一个目录内的直接子文件 `*.tyl` 组成一个包，共享声明空间。按相对路径排序读取，按包收集签名，拒绝包间循环依赖。根包可以是库，run 要求入口包有零参数 main。
- `import "specifier";` 默认用路径最后一段作为文件内的包名。遇到重名或末段无法作为标识符时，用 `import "specifier" as alias;` 指定别名。模块标识是非空字符串字面量，支持普通字符串转义，禁止插值和控制字符。用 `alias::name` 访问公开声明。
- CLI 的 Loader 按 `/` 分割模块标识。`local` 指当前模块根，其他首段是当前清单中的直接依赖别名。`import "ui";` 引入清单选定的包，`import "ui/widgets";` 引入该目录下的子包。禁止通配导入、越过模块根、未声明的传递依赖和重名绑定。
- 声明默认包内可见，`pub` 显式导出。公开签名不得泄露私有类型。既有内联 module 保持原样。包别名、内联模块和顶层声明发生冲突时给出诊断。类型身份取决于模块路径、包路径和声明名，局部别名不产生新类型。
- `import fn` 继续只声明宿主能力。在 `pub opaque Window;` 的 impl 内写 `pub import fn close(self);` 可让其他包调用，省略 pub 时仅在本包可用。直接调用和 defer 适用相同的可见性。引入代码不会自动授予权限，链接时仍由宿主逐项授权。

## 获取与锁定

```sh
tyle init git.example.com/team/demo
tyle add ui --git https://git.example.com/team/toolkit.git --tag v1.2.0 --package packages/ui
tyle add math --git https://git.example.com/team/toolkit.git --tag v1.2.0 --package packages/math
tyle fetch
tyle check .
tyle run .
```

1. 首版直接从 Git 获取，支持 HTTPS 与 SSH URL。`[dependencies]` 的键是源码中的依赖别名，值包含 `git` 地址以及二选一的 `tag`（版本标签）或 `rev`（完整提交 ID）。`tyle add` 更新清单并解析依赖。只有显式依赖管理命令可联网。私有仓库沿用宿主配置的 Git 凭据，清单和锁文件不存密钥。
2. 工具生成的 `tyle.lock` 也采用 TOML，记录直接和传递依赖的模块路径、仓库地址、请求版本、完整提交 ID 和源码内容摘要，随项目提交。手动编辑清单后运行 `tyle fetch`，为新增或修改的依赖生成锁定记录，复用其他已锁定的提交，填充本地缓存并校验内容。标签发生移动时不静默换版本。摘要用于复现和发现变更，首次信任由宿主决定。
3. 同一模块路径在一张依赖图中只允许一个来源和一个提交。不同标签指向同一提交可以合并。冲突时报告两条依赖路径，由开发者显式对齐版本。依赖模块声明自己的直接依赖，最终解析结果以根项目锁文件为准。
4. check 和 run 只读清单、锁文件与缓存。缺项或不一致时给出修复命令。限制依赖数、深度、总源码大小与编译工作量。禁止依赖安装脚本和自动递归拉取 Git 子模块。
5. 宿主的 `Loader::resolve` 接收解码后的字符串与导入方的包身份，并返回规范包身份。嵌入方可将字符串映射到本地文件、已锁定的 Git 快照或虚拟文件系统。源码由 Loader 提供，VM 继续只接收 VerifiedModule。

设计参考 [Go Modules 官方文档](https://go.dev/ref/mod)。借鉴模块路径、包目录和直接访问版本库的方式。Tyle 首版采用精确提交锁定，暂缓自动版本选择、公共代理和中心索引。

## 用户级模块缓存

开发版默认让同一用户的多个项目复用 Git 源码快照，每个项目仍提交自己的 tyle.lock。执行 `tyle cache dir` 查看实际目录。此命令不创建目录。

| 优先级 | 目录 |
| --- | --- |
| 1 | `TYLE_MODULE_CACHE` 指定的绝对目录，适合 CI 或隔离私有项目 |
| 2 | `$XDG_CACHE_HOME/tyle/modules` |
| 3 | `$LOCALAPPDATA/tyle/modules` |
| 4 | `$HOME/.cache/tyle/modules` |

缓存的 v1 目录按 SHA-256 保存源码，按 Git URL 和 tag 或完整 rev 保存查询索引。缓存可能包含私有源码，只使用本人可写的可信目录。需要复现版本时，以项目提交的锁文件为准。

- 有锁时始终按照锁定的提交和摘要读取，缓存缺失或损坏时用 `tyle fetch` 修复。check、run、inspect 和 bundle 不会自动下载。
- 新项目通过 add 或 fetch 解析未锁定的依赖时可复用已缓存的相同 URL 和标签或提交。标签视为不可变，命中时不会向远端查询标签是否移动。发布更新应换新标签或指定新 rev。
- 旧项目的 `.tyle-cache/` 仍可离线读取。全局快照缺失时，显式 fetch 会把通过校验的旧快照复制到共享缓存。项目自带的锁文件和快照不会为其他项目创建标签映射。

## 随源码交付 Git 依赖

```sh
tyle fetch
tyle vendor
tyle check .
```

`tyle vendor` 本身只读本地依赖，要求锁文件和快照已就绪。将 `vendor/tyle/`、tyle.toml、tyle.lock 和项目源码一起交付。只含 Git 依赖的项目可以在空缓存环境离线构建和测试。

每个摘要对应一份 `vendor/tyle/<sha256>.json`，保存仓库根清单和普通 .tyl 文件，包含传递依赖各自的快照。同一仓库多个包共用一份。交付前检查私有源码和再分发许可，移除旧版本中已不再需要的快照。命令不会自动清理文件。

加载顺序为项目 vendor、共享缓存、旧项目缓存。项目内匹配摘要的快照若损坏，加载会直接报错。恢复版本库中的原文件，或移走损坏的快照后重新执行 fetch 和 vendor。验证离线交付是否完整时，可以在干净副本中指定一个空的 `TYLE_MODULE_CACHE` 再运行 check。

| 用途 | 建议 |
| --- | --- |
| 多个项目日常构建 | 共享缓存和各自的 tyle.lock |
| 离线交付完整项目供继续开发 | `tyle vendor`，路径依赖另附源码 |
| 修改上游源码、切换分支、提交 | Anvix repo 和 `--path` |
| 分发给插件用户 | `tyle bundle` 打包实际加载的包 |

## 路径依赖与 Anvix

开发版支持直接读取本地模块。已有 Git 依赖可以继续用 `tyle fetch`，使用 Anvix 的项目也可以让它负责检出和锁定版本。两种来源可以共存，每个模块只选择一个来源。

在 Anvix 的 WORKSPACE.ts 声明仓库。下面的 URL 是示例。

```ts
import { workspace } from "anvix/workspace";
import { git } from "anvix/git";

workspace({ name: "demo" });
git.repository({
  name: "toolkit",
  url: "https://git.example.com/team/toolkit.git",
  branch: "main",
});
```

```sh
anvix repo edit toolkit
tyle add ui --path repos/toolkit --package packages/ui
tyle check .
```

等价的 tyle.toml 声明如下。

```toml
[dependencies]
ui = { path = "repos/toolkit", package = "packages/ui" }
```

- `path` 相对根清单所在目录，指向包含 tyle.toml 的模块，也可以写 `../toolkit`。可选的 `package` 选择模块中的包。使用 `import "ui";`，包内的 `local/` 相对其自己的模块解析。
- 路径依赖只允许在根清单中声明，拒绝符号链接和绝对路径。打开第三方项目之前检查清单指定的本地目录。传递依赖仍可通过 Git 引入，修改后运行 `tyle fetch`。
- 本地源码直接生效。tyle.lock 只记录 Git 依赖。把 `/repos/toolkit/` 加入 .gitignore，提交 Anvix 声明和 anvix.lock。交付前确认工作副本与锁定提交一致，未提交的源码也会进入打包结果。Tyle 不会自动启动 Anvix。

## 打包离线源码

开发版可以把单个文件或多包项目打成一个 UTF-8 JSON 源码包。使用同一版本的 Tyle 加载。

```sh
tyle bundle examples/project -o app.tylb
tyle check app.tylb
tyle inspect app.tylb --json
tyle run app.tylb                  # 42
tyle bundle examples/quickstart.tyl -o quickstart.tylb
tyle test quickstart.tylb
```

打包先通过静态检查和 IR 验证，再原子替换输出。项目包记录入口、编译器加载的每个包的全部 .tyl 文件及导入解析结果。文件名使用虚拟模块路径。未导入的包、Git 历史、依赖缓存、图片和宿主实现都不会写进包。已加载包中的注释和未调用函数仍是明文，分发前检查敏感内容。

接收方不需要原项目、Git 或 Anvix。加载时完全在内存中解析包内导入，缺项即失败，重新编译并验证代码。宿主仍须授权导入并设置执行预算。当前格式版本为 1，上限 8 MiB，实际源码仍受编译器 1 MiB 限制。格式处于预览期，不提供签名、加密或长期兼容保证。

Rust 宿主可用开发版 `tyle` 的默认特性加载已有声明的脚本。

```rust
let bundle = tyle::Bundle::decode(include_bytes!("app.tylb"))?;
let module = bundle.compile(&mut tyle::Project::default(), false)?;
let script = tyle::Host::new().link(module)?;
```

最后一行适用于无需额外授权的模块。需要宿主函数时在 link 前注册对应绑定。还可结合[静态扫描与按需绑定](inspect.md)裁剪 IR。

### 按入口裁剪源码

```sh
tyle bundle examples/quickstart.tyl --tree-shake -o app.tylb
tyle run app.tylb
tyle bundle examples/inspect.tyl --entry main --entry debug_upload -o plugin.tylb
```

普通 bundle 保留完整源码，适合分发测试。发布时加 `--tree-shake`，默认保留 main 和根包公开函数。传入一个或多个 `--entry` 会自动启用裁剪，并用指定的函数替换默认入口集合。宿主按名称调用的回调、生命周期函数和需要保留的测试都应列为入口。未知入口或空入口集合会报 E410。

编译器先检查原程序，结合验证过的调用图和源码引用删除不可达的顶层函数、宿主导入、包导入及无引用的包。随后重新编译验证裁剪结果，成功后再替换输出。常量折叠前的函数、默认参数和闭包仍可引用其他声明，因此采用保守保留。当前不会拆分 impl 或内联 module，也不会删除所有注释、类型和同名引用。不要依赖裁剪来隐藏敏感数据。

Rust 可调用 `Bundle::tree_shake(&mut project, &["main"])` 裁剪已有包，或在创建时使用 `Bundle::file_with_entries` 和 `Bundle::project_with_entries`。详见[静态扫描与绑定](inspect.md#裁剪源码包)。

## 嵌入和诊断

宿主实现 `tyle_compiler::Loader` 的 resolve 和 load。前者依据当前包和 use 分段返回规范包名，后者返回文件名和原始字节列表。相同包名只加载一次。传给 `Project::compile(entry, &mut loader, require_main)`，保留 Project 供 `locate(span)` 查回原路径、源文件和文件内半开字节区间。重新编译会替换源映射，保留旧模块时也应保留对应的 Project。[内存加载器示例](../crates/compiler/tests/project.rs) 不访问文件系统。

## 获取边界

- 根项目还可用绝对 `file:///...` Git URL 做本地开发和测试。传递依赖只接受 HTTPS 或 SSH。只支持 40 位 Git SHA-1 提交 ID。tag、rev 二选一。add 目前仅添加新别名，修改已有依赖请编辑清单后运行 fetch。
- fetch 使用本机 Git，在临时裸仓库中读取根清单和普通 .tyl 文件。没有工作树，不递归检出子模块。提交 tyle.lock，可按需提交 vendor/tyle 中的快照。check 和 run 读取并校验依赖图的本地快照，仅把引用到的包交给编译器。快照损坏时用 fetch 按锁定提交重建。
- 单个清单和锁文件均限 256 KiB，单仓库快照限 16 MiB、1024 个源文件及清单条目。依赖图上限 128 条边，编译图上限 128 个包、32 层、1024 个源文件，总源码与文件分隔预算 1 MiB。单次 Git 传输的磁盘、网络和时间开销由宿主管理。
- 仅在可信的目录运行依赖管理命令，先核对仓库地址、清单和锁文件。Git 客户端配置、凭据、本地目录并发修改和远程仓库均在 VM 隔离范围之外。锁文件和快照摘要不证明发布者身份。测试使用临时本地 Git 仓库，见 [CLI 集成测试](../crates/cli/)tests/packages.rs)。
