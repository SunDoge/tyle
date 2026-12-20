# Tyle 多文件模块与 Git 依赖

`tyle check .` 和 `tyle run .` 编译目录项目。传入文件路径仍按单文件处理。可运行的本地项目见 [examples/project](examples/project)，执行 `cargo run -q -p tyle-cli -- run examples/project` 得到 42。

项目支持包间 `pub const`、`pub fn`、`pub struct`、`pub enum`、`pub interface` 和 `pub opaque`。结构体字段和固有方法分别写 pub。枚举变体跟随枚举可见性。导入依赖包不会将其中的函数加入根包的强类型宿主导出表。签名检查和字段访问检查见[项目测试](crates/compiler/tests/project.rs)。私有字段属于源码访问规则，不适合存放依靠字段隐藏保护的秘密。反射和 JSON 仍会处理结构体字段。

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

## 嵌入和诊断

宿主实现 `tyle_compiler::Loader` 的 resolve 和 load。前者依据当前包和 use 分段返回规范包名，后者返回文件名和原始字节列表。相同包名只加载一次。传给 `Project::compile(entry, &mut loader, require_main)`，保留 Project 供 `locate(span)` 查回原路径、源文件和文件内半开字节区间。重新编译会替换源映射，保留旧模块时也应保留对应的 Project。[内存加载器示例](crates/compiler/)tests/project.rs) 不访问文件系统。

## 获取边界

- 根项目还可用绝对 `file:///...` Git URL 做本地开发和测试。传递依赖只接受 HTTPS 或 SSH。只支持 40 位 Git SHA-1 提交 ID。tag、rev 二选一。add 目前仅添加新别名，修改已有依赖请编辑清单后运行 fetch。
- fetch 使用本机 Git，在临时裸仓库中读取根清单和普通 .tyl 文件。没有工作树，不递归检出子模块。缓存存放于项目的 `.tyle-cache/`，以清单与源码快照的 SHA-256 命名。提交 tyle.lock，忽略缓存。check 和 run 读取并校验依赖图的本地快照，仅把引用到的包交给编译器。快照损坏时用 fetch 按锁定提交重建。
- 单个清单和锁文件均限 256 KiB，单仓库快照限 16 MiB、1024 个源文件及清单条目。依赖图上限 128 条边，编译图上限 128 个包、32 层、1024 个源文件，总源码与文件分隔预算 1 MiB。单次 Git 传输的磁盘、网络和时间开销由宿主管理。
- 仅在可信的目录运行依赖管理命令，先核对仓库地址、清单和锁文件。Git 客户端配置、凭据、本地目录并发修改和远程仓库均在 VM 隔离范围之外。锁文件和快照摘要不证明发布者身份。测试使用临时本地 Git 仓库，见 [CLI 集成测试](crates/cli/)tests/packages.rs)。
