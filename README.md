# Tyle 0.1.0 · 发布候选

Tyle 是用 Rust 实现的静态强类型嵌入式脚本语言。源码使用 `.tyl` 扩展名。编译器先检查类型，再由独立验证器检查指令，默认在寄存器 VM 上执行。宿主决定可调用的能力、内存和执行预算。

[0.1.0 语言约定](LANGUAGE.md) · [版本说明与发布检查](RELEASE.md) · [示例](examples/quickstart.tyl) · [Rust 宿主绑定](BINDINGS.md) · [Plico 网络面板](experiments/plico/UPDATES.md)

```sh
cargo build --release --locked -p tyle-cli
target/release/tyle --version
target/release/tyle run examples/quickstart.tyl    # 42
target/release/tyle test examples/quickstart.tyl   # 2 passed, 0 failed
```

[浏览器 Playground 和 Node.js SDK](web/README.md) 将编译器和寄存器 VM 一起编译到 WebAssembly。运行 `./web/build.sh` 生成静态站点和本地 npm 包目录。

Rust 嵌入可直接使用 [tyle 强类型绑定](BINDINGS.md)，支持 `pub fn` 入口、Rust 函数和 trait 的自动绑定、结构体与枚举派生、具名事件回调和 Future。

[Cell<T> 示例](examples/cells.tyl)演示如何在闭包和调用方之间共享可变状态。普通脚本可直接使用 `let n = Cell<i64>(0);` 和 `n.set(n.get() + 1);`。复制 Cell 会共享同一份状态，`set` 接受同型值并返回 `void`。创建、读取和写入都不能用于 `#[pure]` 函数。普通 VM 中已经执行的写入在 Trap 后仍然生效。

`Cell<Vec<T>>` 支持 `push(x)`，成功追加后返回 `true`。`Cell<Vec<i64>>` 还支持 `insert_unique(x)` 和 `remove_value(x)`，返回是否发生修改。前者仅在值不存在时追加，后者移除首次匹配并保留其余顺序。连续去重插入时，有序列表使用尾部比较或二分查找，较大的乱序列表可在扩容时建立哈希索引。索引也计入 VM 堆额度，碰撞链按访问次数扣 fuel。稳定删除仍需线性移动。普通数组仍按值使用，`get()` 取到的快照不会随后续写入变化。连续编辑可复用容量，取快照和事务内首次写入可能复制整个数组。

[可选 Signal 库](SIGNALS.md)支持按读取追踪依赖、惰性计算、订阅和批量更新。运行 `cargo run -p tyle --features signals --example signals`。

[Plico 桌面示例](gui/README.md)由 Tyle 定义设置面板与点击回调。运行 `cargo run --locked --manifest-path gui/Cargo.toml`。追加 `-- --permissions` 可打开[权限计算器](gui/README.md#unix-权限计算器)。

[C 与 C++ 嵌入](crates/ffi/)README.md)提供头文件、静态库和动态库。用 `./scripts/test-ffi.sh` 验证两个宿主。

[defer 资源清理](LANGUAGE.md#defer-资源清理)支持在离开词法块、任务取消或触发 Trap 时逆序调用预先授权的同步宿主清理函数。

[显式捕获闭包](LANGUAGE.md#显式捕获闭包)可按值捕获并在函数返回后调用。类型统一写作 `fn(i64) -> i64`、`fn()` 等。`[id] || save(id)` 保存创建时的 id，`[] || 42` 无需分配环境。见[示例](examples/closures.tyl)与 [Rust GUI 回调](BINDINGS.md#保存带捕获的回调)。

[开发工具](TOOLING.md)包含 `tyle fmt`、`tyle test` 和 `tyle lsp`。用 `tyle test examples/schema.tyl` 运行[编译期构造 User 和纯函数校验](SCHEMA.md)的示例。

## 从源码运行

使用 Rust 2024 edition 和 Rust 1.100 或以上工具链，实测 rustc 1.100.1。编译器和 VM 等核心 crate 禁止 unsafe Rust，独立的 tyle-ffi 在 C ABI 边界处理裸指针。Cargo.lock 固定依赖版本。

```sh
cargo build --locked -p tyle-cli
target/debug/tyle check examples/types.tyl
target/debug/tyle run examples/clarity.tyl       # 42
target/debug/tyle run examples/types.tyl         # true
target/debug/tyle run examples/sum.tyl           # 45
target/debug/tyle run examples/numbers.tyl       # 9007199254740993
target/debug/tyle run examples/widths.tyl        # true
target/debug/tyle run examples/build.tyl         # 7
target/debug/tyle run examples/json.tyl          # 37
target/debug/tyle run examples/try.tyl           # Ada: unknown
target/debug/tyle run examples/containers.tyl    # 42
target/debug/tyle run examples/pure.tyl          # 38
target/debug/tyle run examples/iterators.tyl     # 18
target/debug/tyle run examples/loops.tyl         # 42
target/debug/tyle run examples/search.tyl        # 67
target/debug/tyle run examples/gui.tyl           # 42
target/debug/tyle run examples/window.tyl        # 608
target/debug/tyle run examples/inference.tyl     # 42
cargo run -q -p tyle-compiler --example build_rule
cargo run -q -p tyle-compiler --example host_widget
cargo run -q -p tyle --example bindings
cargo run -q -p tyle-cli -- run examples/closures.tyl  # 42
cargo run -q -p tyle-cli --features wasm -- run --wasm examples/build.tyl
```

[构建规则](examples/rule.tyl) 要求 CppInfo 和声明动作的权限。普通 CLI 会拒绝它。[Rust 示例宿主](crates/compiler/)examples/build_rule.rs) 提供两项授权，调用后打印 `compile sdk/include/input.cpp`，不会执行命令。

| 接口 | 约定 |
| --- | --- |
| `tyle --version`、`tyle --help` | 显示版本或可用命令 |
| `tyle check [--json] PATH` | 允许无 main 的库模块。成功静默退出 |
| `tyle run [--fuel N] [--wasm] PATH` | 零参数 main，默认 1,000,000 fuel。仅构建时启用 wasm 功能才接受 --wasm |
| `tyle test [--fuel N] [PATH]` | 逐项执行入口包的测试 |
| `tyle fmt [--check] [PATH ...]`、`tyle lsp` | 格式化与编辑器服务 |
| 退出 0 / 1 | 成功 / 输入 E001–E003、解析 E1xx、语义 E2xx、验证或后端 E3xx 出错 |
| 退出 2 / 3 | 运行失败 / 参数错误 E400 |

check 和 run 将诊断写入 stderr，遇第一个错误即停。文本行列从 1 开始，列按 Unicode 标量计数。JSON 每行一个对象，字段为 `file`、`code`、`message`、`start`、`end`，区间为 UTF-8 字节偏移 [start, end)。缺少位置时为 [0, 0)。CLI 打印整数、浮点数、布尔值、类型名或文本。二进制和聚合值可由宿主通过堆接口读取。

| Trap 码 | 原因 |
| --- | --- |
| T000–T003 | 工作区分配、OutOfFuel、StackLimit、SlotLimit |
| T004–T007 | 签名不符、找不到函数、除零、算术溢出 |
| T008–T012 | 变体错误、堆上限、atom 上限、无效句柄、越界或缺少键 |
| T013–T015 | 权限不足、解码错误、宿主错误 |
| T016–T017 | 宿主分配失败、并发任务上限 |
| T018 | 同步调用遇到可挂起导入 |
| T019 | defer 登记上限 |

## 语言

目录项目使用 [tyle.toml 和 Git 子包](MODULES.md)。运行 `cargo run -q -p tyle-cli -- run examples/project` 验证跨文件调用。单文件仍支持内联命名空间。

- **函数与绑定**　[类型值](examples/types.tyl) 与 [循环](examples/sum.tyl)。函数支持前向引用和互递归。`let` 和参数不可重新赋值，`let mut` 允许同型赋值。内层块可遮蔽外层局部绑定，禁止隐藏类型、函数和模块。非 void 函数不能沿可达路径落出函数体。type_of 先执行一次实参。默认整数为受检 i64，除法向零截断。运行时 type 值不能用于静态标注。
- **[数值](examples/numbers.tyl)**　支持 [i8/i16/i32/i64、u8/u16/u32/u64、usize/isize、f32/f64](LANGUAGE.md#定宽数值)。整数按声明宽度检查溢出，浮点按声明精度逐步舍入。`i64` 独立保存全部 64 位，范围为 −2⁶³ 到 2⁶³−1。`f64` 使用 IEEE 754 双精度，支持 `1.5`、`2e-3`、负号、四则运算和比较。浮点字面量必须有限。浮点除零按 IEEE 754 产生无穷或 NaN。混合运算须显式转换，`f64(i)` 对不能精确表示的整数舍入，`i64(x)` 向零截断，对非有限值或越界值触发 Overflow。无 NaN 装箱。
- **模式匹配**　[枚举与 match](examples/build.tyl)。支持单元、位置和具名载荷。具名参数按源码顺序求值、按声明顺序存储。已知目标枚举时可直接构造 `.Ok(user)`，见 [JSON 校验示例](examples/validation.tyl)。模式可写 `.Ok(.Some(n))` 或 `.Done { code, .. }`，支持完整路径、通配符 `_`、整数和布尔字面量。见[模式简写](LANGUAGE.md#match-模式简写)。守卫不参与穷尽证明。E212 表示被遮蔽的模式，E213 附遗漏样例，E214 表示模式矩阵超出预算。禁止递归内联布局和枚举隐式相等。
- **数据类型**　不可变 UTF-8 文本 str 与二进制 bytes。`text.bytes()` 提供零拷贝视图，`str.from_utf8(data)` 检查编码，`text.chars()` 按 Unicode 标量遍历。见[示例](examples/utf8.tyl)和 [Rust 互操作](RUNTIME.md#rust-字符串互操作)。`struct` 按名义区分，`type A = B;` 声明透明别名。用 `module geometry { struct Point { x:i64 } }` 定义同一源码内的命名空间，通过 `geometry::Point` 引用。通过 `type_info(t).name`、`type_info(t).fields`、`type_info(t).variants` 读取反射信息，后两者返回 JSON 描述字符串。宿主可直接读取 Registry 的结构化描述。opaque 声明的对象只能由宿主提供。用 [ptr<T> 和 HostPtr](RUNTIME.md#rust-对象与动态分发) 可从脚本调用 Rust trait 对象。
- **精确类型**　类型字面量、不可变别名和 type_of 可保留精确类型，`Type<User>` 限定特定类型值，允许拓宽为 type。在 `if t == User { ... }` 内可收窄不可变的动态类型。见[解码示例](examples/json.tyl)和[测试](crates/compiler/)tests/runtime.rs)。[JSON 解码](LANGUAGE.md#json-解码) 支持数值、布尔、字符串、嵌套结构体、数组、Option、字符串键 Map 和枚举。null 或缺失字段仅对 Option 合法。解码错误以 str 返回。
- **[数组](examples/arrays.tyl)**　动态集合写作 `Vec<T>`，定长值写作 `Array<T, N>`，两者都支持 `xs[i]`。旧的 `Array<T>` 要改成 `Vec<T>`，包括构造函数、签名和 JSON 解码的目标类型。见[长度与初始化规则](LANGUAGE.md#容器操作)。
- **泛型**　[泛型与容器](examples/containers.tyl)。按需单态化函数、枚举和结构体。可以显式写出 `identity::<i64>(42)`，也可以让编译器从调用位置推导。Option 和 Result 使用普通泛型枚举定义。[try 块](examples/try.tyl) 用末尾表达式构造 Ok，`?` 把 Err 传播到最近的 try 或兼容的返回边界。Option 返回函数也支持传播 None。Trap 始终终止调用。[容器方法](LANGUAGE.md#容器操作) `xs.push(v)` 和 `m.put(k, v)` 返回新容器，`m.get(k)` 读取值，`m.keys()` 按首次插入顺序返回键。`s.len()` 对字符串计 UTF-8 字节。`s.intern()` 将 str 规范化为受限 atom。浮点数可作容器元素和 Map 的值，暂不支持浮点键。
- **编译期计算**　[编译期求值与类型派生](examples/pure.tyl) 在独立的验证后 VM 中执行。后端选择、两套执行器的测量与限制见[测量记录](MEASUREMENTS.md)。

## 结构化接口

```tyle
interface Draw {
    fn draw(self, scale: i64) -> i64;
}

#[implements(Draw)]
struct Button { width: i64 }

impl Button {
    fn draw(self, scale: i64) -> i64 { return self.width * scale; }
}

fn render(widget: Draw) -> i64 { return widget.draw(2); }
fn main() -> i64 { return render(Button { width: 21 }); }
```

方法签名匹配时自动满足接口。去掉 `#[implements(Draw)]` 仍可运行，保留它可在声明处检查实现。运行 `cargo run -q -p tyle-cli -- run examples/interface.tyl` 看[完整示例](examples/interface.tyl)如何组合接口、约束泛型和遍历不同实现的值，输出 42。详见[接口规则](LANGUAGE.md#结构化接口)。

## 声明属性

`#[pure]` 用于具名函数定义，`#[trailing]` 还可用于同步导入。两个名称在属性之外可以作为普通标识符。关键字 `type` 保持不变。属性在模块限定、泛型实例化与类型求值前解析，纯度和回调签名仍由编译器检查。

`#[no_suspend]` 检查函数或方法不会挂起，`#[suspend]` 用于可挂起的宿主导入。函数属性目前不接受参数。结构体和枚举另可用 `#[implements(Draw)]` 断言接口。`#[test]` 声明零参数布尔测试。每个函数最多使用一个函数属性。未知属性、格式错误、重复、冲突和位置错误分别报告 E105 到 E109。后续面向接口的声明属性见[设计草案](ATTRIBUTES.md)。

## 双向类型检查与局部推导

具名函数的参数、非 void 返回类型和结构体字段必须标注类型。省略返回类型等价于 `-> void`。函数体末尾无分号的表达式直接返回，例如 `fn add(a: i64, b: i64) -> i64 { a + b }`。详见[函数返回值](LANGUAGE.md#函数返回值)。无标注的局部变量从初始化表达式推导，后续赋值不能改变类型。已知的预期类型会传到初始化、赋值、实参、返回值、结构体字段、容器元素、match 分支及部分迭代器回调。见[完整示例](examples/inference.tyl)。

```rust
#[pure]
fn choose<T>(sample: T) -> type { return T; }
type Width = choose(1.0);

fn identity<T>(x: T) -> T { return x; }
fn empty<T>() -> Vec<T> { return Vec<T>(); }

fn main() -> Width {
    let widths: Vec<Width> = empty();
    let items = widths.push(16).push(24);
    let extra: Width = identity(2);
    return items.iter().map(identity).sum() + extra;
}
```

- 整数字面量默认是 i64。在要求 f32 或 f64 的位置可直接写能精确表示的整数，包括负值。无法精确表示时报告 E229，可用 `f32(...)` 或 `f64(...)` 显式舍入。变量不会隐式转型，二元运算保持同型要求，`1.0 + 1` 仍报错。
- 泛型函数从预期结果和全部直接实参收集约束，再确定整数字面量的表示，支持嵌套容器、多个类型参数、精确的 `Type<T>` 和迭代器中的具名回调。调用位置无法确定所有类型参数时报告 E230。实参仍从左到右执行，推导不会回看后续语句。
- `match` 的分支结果必须同型。所有分支都返回相同的精确类型值时保留该精度，返回不同类型值时只能推导出 `type`。编译期类型表达式和运行时函数使用同一套检查规则。

## 迭代器与尾随 lambda

[自定义迭代器](examples/iterator.tyl) 可以作为 `Iterator<i64>` 参数传递，也可以使用泛型约束 `I: Iterator<i64>`。直接调用 `counter.next()` 更新可变绑定，`for` 遍历游标副本。运行 `cargo run -q -p tyle-cli -- run examples/iterator.tyl` 输出 12。

```rust
fn main() -> i64 {
    let limit = 5;
    let squares = (0..10)
        .filter(|x| x < limit)
        .map(|x| x * x)
        .fold(0, |acc, x| acc + x);
    let mut total = squares;
    for i in 1..=3 {
        total = total + i;
    }
    return total;
}
```

这个程序返回 36。范围端点从左到右各计算一次。`..` 不含终点，`..=` 包含终点，降序使用 `(1..=3).rev()`。范围端点须为同一种整数类型。循环变量不可变，`_` 忽略绑定，无标签的 `break` 和 `continue` 作用于最内层循环。`loop`、`while` 和 `for` 都支持[循环标签](LANGUAGE.md#循环与标签)，例如 `'outer: loop { ... }` 内可用 `continue 'outer;` 或 `break 'outer;`。`loop` 可以返回值，例如 `let x = loop { break 42; };`。见[从嵌套循环返回 Option](examples/search.tyl)。不支持三段式 for。

- 数组和 bytes 直接遍历或调用 `.iter()`。bytes 每项为 u8，长度与下标为 i64。Map 用 `for (key, value) in m`，保持首次插入顺序。循环内给原容器变量重新赋值不会改变本轮遍历的来源。
- 单值流支持 `.map`、`.filter` 和末尾的 `.enumerate()`。反转放在这些适配器之前。可用 `for (i, x) in xs.iter().enumerate()` 取得从 0 开始的序号。数值流可用 `.sum()`，空流返回对应类型的零。`.fold(seed, reducer)` 的回调结果须与初值同型。
- 迭代链使用 `.map(|x| x*x)` 或 `.map(square)`，也可以把表达式 lambda 传给 filter 和 fold。lambda 可以读取外层绑定。适配器链在消费处展开。见[迭代示例](examples/iterators.tyl)。

## 显式开启 GUI 尾随块

```rust
#[trailing]
fn panel(visible: bool, #[noescape] body: fn() -> i64) -> i64 {
    if visible { return body(); }
    return 0;
}

fn main() -> i64 {
    let width = 40;
    return panel(true) { width + 2 };
}
```

只有带 `#[trailing]` 的具名函数或同步导入允许这种写法。临时块对应最后一个参数 `#[noescape] body: fn(...) -> T`。普通实参放在括号内。没有普通参数时仍须写空括号，如 `row() { width }`。普通函数和迭代器方法均拒绝尾随 lambda，`.map { |x| x*x }` 是语法错误。

带参数的尾随块把参数放在大括号之前。参数数量和类型由最后一个回调签名确定。参数不可赋值，可使用 `|x, y|` 绑定多个参数或用 `_` 忽略参数。零参数块省略竖线。见[窗口示例](examples/window.tyl)。

```rust
struct UI { width: i64 }
#[trailing]
fn window(title: str, #[noescape] body: fn(UI) -> i64) -> i64 {
    return body(UI { width: 640 });
}

fn main() -> i64 {
    let padding = 16;
    return window("Settings") |ui| {
        ui.width - padding * 2
    };
}
```

块内可写语句，以最后一个表达式或显式 return 给出结果。块内的 return 仅结束当前块。普通实参先求值一次。块仅在执行 `body(...)` 时求值，每调用一次都重新执行，可以读写调用处的局部变量。隐藏的面板可以完全跳过子控件。最后一个参数带有 `#[noescape]` 时，临时块在编译期展开，禁止逃逸、保存和跨块跳转，这种模板不能作为宿主入口或导入。见[嵌套示例](examples/gui.tyl)，它演示布局计算与条件执行，绘制仍由宿主负责。[响应式布局](crates/wasm/)examples/common/layout.tyl) 演示宿主传入窗口宽度后，如何在单列与双列之间切换。

## `#[pure]` 与 type

```rust
struct Sample { value: i64 }
#[pure]
fn upgrade(base: type) -> type {
    let widened = with_field(base, "value", f64);
    return with_field(widened, "valid", bool);
}
type Reading = upgrade(Sample);
```

`#[pure] fn` 可修改局部变量，只能调用其他纯函数和无外部效果的内建操作。编译器拒绝在纯函数内访问宿主导入、Provider、动作声明及 atom 驻留，包括不可达分支。普通调用有已知标量实参时，编译器尝试提前执行。预算耗尽或遇到陷阱时保留原调用。传入动态参数时仍可运行。纯函数不保证终止。

`type Name = ...;` 要求编译期得到类型。选择已有类型时创建透明别名。`with_field` 可添加或替换结构体字段，结果声明为独立的名义结构体，原类型保持不变。构造布局的函数及其纯调用链只在编译期可用。可串联修改同一结构体，若要将派生类型作为字段，请先用 type 命名。类型计算依赖的其他计算结果须先声明。

`const` 要求初始化表达式在编译期求值成功。可在模块或函数体内声明，类型标注可省略。普通 `let` 可以依赖运行时输入。完整示例见 [constants.tyl](examples/constants.tyl)。

```tyl
#[pure] fn square(x: i64) -> i64 { x * x }
const SIZE = square(16);
const VERSION: str = "0.1.0";

fn main() -> i64 {
    const HALF = SIZE / 2;
    HALF
}
```

运行 `tyle run examples/constants.tyl` 输出 42。上面的独立片段返回 128。

## Rust 嵌入

依赖 `tyle-compiler` 和 `tyle-vm`。`compile` 接受库，`compile_script` 检查入口，`compile_named` 接受宿主的模块名和版本。预构造指令的宿主只需依赖 VM，见[最小宿主](crates/vm/)examples/minimal.rs)。

```rust
use tyle_vm::{Frame, Slot, Type, Value, Vm};
let m = tyle_compiler::compile(
    b"fn select(flag:bool,a:type,b:type)->type{if flag{return a;}return b;}"
).unwrap();
let mut slots = [Slot::default(); 3];
let mut frames = [Frame::default(); 1];
let mut vm = Vm::new(&m, &mut slots, &mut frames);
let args = [Value::Bool(false), Value::Type(Type::Bool), Value::Type(Type::I64)];
assert_eq!(vm.call("select", &args, 10), Ok(Value::Type(Type::I64)));
```

可跨线程共享 VerifiedModule。函数前 params 个寄存器对应形参。frame_size 返回物理槽数，slots_for_depth 用最大帧宽乘深度，溢出返回 None。CLI 可失败预分配 128 帧。调用返回或失败后清空用过的工作区。M1 基础指令的执行路径保持零分配。使用扩展对象、原生操作或 Wasmi 时会用到额外的内存。

### 可选的状态热重载

需要保留 UI 状态时，用 `#[state]` 标出一个结构体并提供 `#[pure] fn init() -> AppState`。宿主按需调用 `tyle_compiler::reload::LiveModule::reload`，无需文件监听器。运行 `cargo run -q -p tyle-compiler --example reload` 可看到[旧脚本](examples/reload/v1.tyl)的用户名和计数保留，[新脚本](examples/reload/v2.tyl)的新增字段采用初值。

[宿主示例](crates/compiler/)examples/reload.rs)中的 `call` 自动将状态作为第一个参数，成功返回同一状态类型才更新它。调用 `collect` 时状态始终保留，宿主需传入其他仍使用的堆值。重载先编译、验证、检查新授权，再在独立堆上初始化和复制字段。成功后独占替换，失败时旧版本仍可用。旧模块可通过 Arc 留给独立 VM 中的在途任务。重载期间两代内存同时存在，初始化受 fuel 和工作区限制，宿主复制字段会额外消耗时间与内存。详见[状态规则](LANGUAGE.md#可选状态)。

### 协作式任务

[有栈协程示例](examples/async.tyl) 展示普通函数嵌套调用和带值或无值的 `yield`。以下示例从仓库根目录读取脚本并逐次恢复。应用也可以将任务保存在事件循环中，每帧调用一次 `next()`。

```rust
use tyle_vm::{Frame, Slot, Step, Value, Vm};
let source = std::fs::read("examples/async.tyl").unwrap();
let module = tyle_compiler::compile(&source).unwrap();
let mut slots = vec![Slot::default(); module.slots_for_depth(2).unwrap()];
let mut frames = [Frame::default(); 2];
let mut vm = Vm::new(&module, &mut slots, &mut frames);
let mut task = vm.task("main", &[], 100);
assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(10))))));
assert_eq!(task.next(), Some(Ok(Step::Yielded(None))));
assert_eq!(task.next(), Some(Ok(Step::Yielded(Some(Value::I64(21))))));
assert_eq!(task.next(), Some(Ok(Step::Returned(Value::I64(42)))));
assert_eq!(task.next(), None);
```

需要把执行权定期交回 GUI 事件循环时，用 `task.resume(10_000)` 代替 `task.next()`。收到 `Step::TimeSliceExpired` 后保存任务，下一帧再恢复。时间片不会重置总 fuel。异步宿主可用 `task.drive().await`，或通过 `drive_with_slice` 自选每次 poll 的指令上限。见[宿主时间片](RUNTIME.md#宿主时间片)。

运行 `cargo run -q -p tyle-cli -- run examples/async.tyl` 输出 42。CLI、`Vm::call` 和 Wasm 同步执行至返回或 Trap，跳过中间值的导出。需要暂停时使用寄存器 VM 的 `task` 接口。见[语言规则](LANGUAGE.md#有栈协程)和[任务生命周期](RUNTIME.md#任务生命周期)。

### 异步宿主请求

```tyle
#[suspend] import fn lookup(key: str) -> i64;
fn load() -> i64 { return lookup("answer") + 1; }
fn main() -> i64 { return load(); }
```

运行 `cargo run -q -p tyle-compiler --example suspend` 输出 42。[Rust 示例](crates/compiler/)examples/suspend.rs) 展示授权、提交请求和恢复协程。详见[宿主协议](RUNTIME.md#可挂起的宿主调用)。

### 启动子任务

在普通函数中用 `task worker(1);` 启动返回 void 的子任务。寄存器 VM 按 FIFO 在 yield 或任务结束时切换。整个任务组共享 fuel，任意 Trap 都终止整组。运行 `cargo run -q -p tyle-cli -- run examples/tasks.tyl` 得到 42。见[示例](examples/tasks.tyl)、[语义与执行顺序](LANGUAGE.md#task-并发语句)和[宿主容量配置](RUNTIME.md#并发任务组)。Wasm 暂不支持 task。

### 每实例分配器

使用 `Runtime::new_in(limits, &allocator)` 借用实现 `std::alloc::Allocator + Sync` 的宿主分配器。也可用 [固定缓冲区示例](crates/compiler/)examples/fixed_memory.rs)，在调用前一次性分好对象表、GC 工作区和各载荷池。

```rust
use tyle_vm::{FixedBuffer, Limits, Runtime, Vm};
let buffer = &FixedBuffer::<65536>::new();
let limits = Limits { objects: 128, atoms: 8, ..Limits::default() };
let runtime = Runtime::from_buffer(limits, &buffer).unwrap();
let mut vm = Vm::with_runtime(&m, &mut slots, &mut frames, runtime);
```

```sh
cargo run --locked -q -p tyle-compiler --example fixed_memory
cargo test --locked -p tyle-compiler --test host_allocator --test allocator_edges
```

固定缓冲区不会自动回退到系统堆。上限或固定分区耗尽返回 `HeapLimit`，分配器拒绝申请返回 `OutOfMemory`。编译、验证、模块、宿主注册表与回调、可选 Wasmi 引擎有独立的内存需求。[运行时文档](RUNTIME.md#内存和回收协议) 说明分区、日志和计量边界。

重复调用时，宿主可在每次调用后执行 `vm.runtime.collect_if_needed(&roots)`，将仍需持有的值列为根。长期复用 VM 时，可先调用一次 `vm.runtime.heap.enable_incremental_gc()` 启用分步回收。需要在脚本执行期间自动回收时，另用 `vm.set_auto_gc(true)`，并用 `vm.persist(value)` 保留宿主还要使用的堆对象。显式 `collect(&roots)` 始终执行全量回收。详见[运行时文档](RUNTIME.md#内存和回收协议)和[GC 测量记录](experiments/gc/README.md)。

宿主通过 `Runtime::grant` 为 `import fn inc(x:i64)->i64;` 这样的声明提供签名、预扣成本和 Rust 函数。通过 `provide` 绑定供 `dep::get(T)` 查询的 Provider，`allow_missing` 授权查询不存在的 Provider，`allow_actions` 授权脚本通过 `build::action(name, input)` 声明动作。link 和调用入口检查整个模块，执行操作时再次检查。错误终止会回滚本次动作声明。宿主回调自身的外部副作用不能回滚。enable_recording 记录成功的宿主调用和 Provider 查询，记录使用外部类型标识、内容及宿主键。确定性执行要求宿主提供稳定的输入和对象键。

## 验收

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo test --workspace --release
cargo run -q -p tyle-cli -- check examples/types.tyl
cargo run -q -p tyle-cli -- run examples/types.tyl
cargo run -q -p tyle-cli -- run examples/sum.tyl
cargo run -q -p tyle-cli -- run --fuel 1 examples/sum.tyl
```

最后一条预期退出 2 并报告 T001 OutOfFuel。扩展验收可执行 `cargo test --workspace --all-features`、`./scripts/measure.sh` 和 `./scripts/compare.py`。同机对照使用 `./scripts/luau.py` 和 `./scripts/quickjs.py`。

[运行时边界与资源限制](RUNTIME.md) 说明内存、回收、权限和未覆盖的安全边界。当前版本是实验性实现，不承诺生产级隔离、稳定 ABI 或磁盘字节码兼容性。

### 属性测试和模糊测试

`cargo test --workspace` 会运行 [proptest 属性测试](crates/compiler/)tests/properties.rs)。一项通过宿主传入完整范围的 i64，用 Rust 的受检算术对照脚本的计算结果和首个 Trap。另一项根据两条分支各自写过的寄存器集合预测验证结果，并对通过验证的模块执行两个分支。单独复跑可指定每项的用例数和随机种子。

```sh
PROPTEST_CASES=2048 PROPTEST_RNG_SEED=42 cargo test --locked -p tyle-compiler --test properties
```

[cargo-fuzz](fuzz/Cargo.toml) 使用独立工作区。普通构建无需安装 nightly 或 cargo-fuzz。首次使用时安装工具，随后从仓库根目录运行。

```sh
rustup toolchain install nightly
cargo install cargo-fuzz --locked
RUNS=100000 SEED=42 ./scripts/fuzz.sh
```

可在脚本后加 `compile` 或 `verify` 单跑一个目标。默认每个目标 10,000 次。

- [compile](fuzz/fuzz_targets/compile.rs) 用 examples 作为种子，直接输入字节，覆盖 UTF-8 检查、解析、类型检查、降低和验证。脚本限制输入为 4 KiB。
- [verify](fuzz/fuzz_targets/verify.rs) 从分支、回边和递归种子变异出最多 128 条指令。通过验证后分别传入两个布尔值，每次调用限制为 256 fuel、8 帧和 64 个 Slot。四字节分组仅用于生成测试数据。当前使用固定函数签名和寄存器类型，不覆盖全部原生操作和宿主能力。

增量语料保存在 `fuzz/corpus/`。已有语料会影响随机探索顺序，复现崩溃时使用保存的输入，如 `cargo +nightly fuzz run compile fuzz/artifacts/compile/<文件名>`。可用 `cargo +nightly fuzz tmin compile <路径>` 缩小样本，再把触发条件加入常规回归测试。

## 许可证

Tyle 使用 [Apache License 2.0](LICENSE)。
