# Tyle 语言约定

[Tyle Core 1.0 与源码兼容性](stability.md)列出稳定子集。本文也包含预览和实验特性。

适用于编写脚本、生成代码和实现宿主。以[可执行示例](../examples/quickstart.tyl)和[版本回归测试](../crates/compiler/tests/v010.rs)核对规则。[版本说明](RELEASE.md)划分本版范围和实验接口。

## 注释与 API 文档

```tyl
//! 本文件提供尺寸换算。
/*! 所有尺寸均为逻辑像素。 */

/// 将逻辑尺寸乘以缩放因子。
///
/// 因子默认为 2。
pub fn scale(size: i64, factor: i64 = 2) -> i64 {
    /* 临时关闭一段逻辑时可以嵌套 /* 原注释 */。 */
    size * factor // 保留整数精度
}

/** 窗口选项。 */
struct Options {
    /// 初始宽度。
    width: i64,
}
```

- `//` 到行末，`/* ... */` 可跨行、可嵌套。未闭合的块注释报 E110，位置从未闭合的外层起始符开始。
- `///` 和 `/** ... */` 记录紧接其后的声明。注释放在属性之前，空行或普通注释会中断关联。用空的 `///` 在 Markdown 中分段。`////` 和 `/*** ... */` 作为普通分隔注释处理。
- `//!` 和 `/*! ... */` 写在文件开头或内联 module 的左花括号后，说明整个模块。
- 字符串和原始字符串里的注释标记属于文本。插值表达式中的注释遵循普通词法规则。
- [文档查询与编译器接口](TOOLING.md#查询-api-文档)按需读取源码。注释不进入 VM 指令。源码包仍包含原始注释。

## 推荐写法

| 场景 | 当前约定 |
| --- | --- |
| 声明与更新 | `let x = 1;`、`let mut n = 0;`、`n = n + 1;`。绑定必须初始化 |
| 函数 | `fn inc(n: i64) -> i64 { n + 1 }`。无结果时省略 `-> void`。提前返回写 `return value;` |
| 调用 | `adjust(40, bonus: 2)`。位置在前，命名在后，按书写顺序求值。参数名属于命名调用的源码契约 |
| 路径与类型实参 | `pkg::f(x)`、`obj.field`、`obj.method()`、`id::<i64>(x)`。推导唯一时优先 `id(x)` |
| 数据 | `struct` 和封闭 `enum`。构造时写全没有默认值的字段。预期枚举已知时，构造和匹配都可写 `.Some(x)`。无隐式 null |
| 组合 | `interface` 以方法集匹配，`impl` 提供方法。无需声明继承关系或选择分发方式 |
| 错误 | 缺失用 `Option<T>`，可恢复错误用 `Result<T,E>`。用 `?` 传播、`try` 建立局部 Result 边界、`match` 消费。Trap 交给宿主 |
| 迭代 | `for x in source`、`while`、`loop`。标签和 `break value;` 用于明确退出路径 |
| 回调 | 类型写 `fn(i64) -> i64`，保存闭包写 `[base] |x| base + x`。只有标记 `#[trailing]` 的调用可接尾随块 |
| 并发和清理 | 普通调用可以挂起，`spawn` 启动任务，`select` 等待任务、通道和宿主操作，`yield` 让出执行权，宿主驱动。块内 `defer` 只登记同步 void 导入 |
| 模块与权限 | 项目使用 `tyle.toml`、`import` 和 `pub`。`import fn` 需宿主授权，公开可见性不授予能力 |

## 显式泛型实参

声明和类型位置使用 `<T>`。表达式和模式里显式指定泛型实参时使用 `::<T>`（turbofish），包括构造容器、构造或匹配枚举、传递类型值。尖括号内是类型位置，因此嵌套类型只在最外层写一次 `::`。推导和上下文简写保持不变。

```tyl
fn main() -> bool {
    let rows: Vec<Vec<i64>> = Vec::<Vec<i64>>([42]);
    let data = Map::<str, i64>{"answer": rows[0][0]};
    let x: Option<i64> = .Some(data["answer"]);
    match x {
        Option::<i64>::Some(n) => n == 42 && type_of(rows) == Vec::<Vec<i64>>,
        .None => false,
    }
}
```

迁移旧脚本时，将构造表达式 `Vec<i64>()` 改为 `Vec::<i64>()`，将 `Option<i64>::Some(x)` 改为 `Option::<i64>::Some(x)`。类型标注、类型别名右侧和泛型约束仍写 `Vec<i64>` 等类型名。直接作为值传入时写 `json::decode(Vec::<i64>, text)`。错误码 E272 指示类型与表达式位置的拼写混用。

## 类型值和求值时机

| 表达式 | 布局与求值约束 |
| --- | --- |
| `let t = select(flag, bool, i64);` | 运行时可选择类型值。寄存器的静态类型始终是 type。不能再写 `let x: t = 1;` |
| `fn parse<T>(kind: Type<T>, data: T)` | 精确类型值关联泛型形参。普通 type 值需要先静态收窄 |
| `const SIZE = square(16);` | 在编译期求值。允许显式标注类型，如 `const SIZE: i64 = 256;` |
| `type Id = i64;` | 透明别名，不创建新的名义身份 |
| `type Wide = with_field(Base, "id", i64);` | 编译期构造独立结构体。Base 保持不变。类型求值超限即编译失败 |
| `#[pure] fn square(x: i64) -> i64 { x * x }` | 限制外部效果。允许预先计算，普通调用仍可在运行时执行。构造布局的调用链只在编译期存在 |
| `type_info(T).fields` | 当前返回只读 JSON 描述文本。不能借此修改类型、创建权限或改变已验证寄存器布局 |

类型构造和运行时反射的边界见[编译期 Schema 示例](SCHEMA.md)。普通函数可按需接收类型值；不引入隐式动态类型、通用 AST 宏或运行时布局生成。

## 设计原则

**一段代码的语法结构不应因为别处多了一条声明而改变。** 新声明可以使名字发生冲突，此时编译器应指出冲突，不能把原来的比较静默改读为特化调用。评审语法时，依次考虑语义唯一、局部可理解、行为可预测、可静态验证、可读、简洁。手写和生成的代码遵循同一套规则。

1. **语法边界可见。** 函数调用有圆括号。声明属性写在声明前。路径、字段、类型实参和块各有明确的分隔方式。空白和换行不负责消歧。
2. **名字有明确的作用域。** 绑定不能隐藏可见类型、函数或模块。入口包的函数对依赖包和 SDK 前置包不可见，因此这些包里的局部变量可以与入口函数同名。不同字段可以与其他类型的字段同名。别名展开和泛型替换应保留字段及变体的拼写。
3. **类型推导只接受唯一解。** 具名函数的参数、非 void 返回类型和字段类型必须显式声明。局部变量可由初始化表达式推导。上下文可以确定字面量的表示，不能改变变量已经确定的类型。信息不足时要求显式标注。
4. **值的变化可追踪。** 不隐式构造、借用、转换数值或把整数当成布尔值。运算符限于明确定义的内建操作。未来若开放重载，必须有唯一静态解析结果。
5. **控制流与效果可追踪。** 从左到右求值，保留副作用与陷阱。返回、传播错误、丢弃结果均需有明确语义。没有默认 I/O。属性不能自行授予权限或跳过验证。
6. **工具能给出可复核的解释。** 诊断有稳定错误码和半开 UTF-8 字节区间，类型不匹配时尽可能指出预期与实际类型。语法变更要同步更新文法、正反例和执行测试。格式化应统一且幂等，不能用格式化修补语义歧义。

**无歧义的语法糖可以保留。** 若两种拼写可以唯一解析，且静态类型、求值顺序、执行次数、可见副作用与陷阱语义均一致，示例和代码生成器优先用较短的写法，节省 token。例如保留 `let x = 1;`、`let n: u8 = 1;` 和可唯一推导的 `identity(x)`。推导不唯一时显式指定类型。尾随块仍限标注了 `#[trailing]` 的函数。

这些是长期设计约束。当前前端仍会在解析前展开模块、别名和泛型，区分类型名与变量名时仍会查询类型注册表。这里记录的是已收敛部分的文法，没有宣称整个语言已可脱离符号表解析。[格式化器](TOOLING.md)在写回前核对词法序列。

## 函数返回值

省略返回类型等价于写 `-> void`，适用于函数、导入、方法、接口签名和闭包类型。例如 `fn(i64)` 与 `fn(i64) -> void` 是同一个类型。具名函数不从函数体推导返回类型。

```tyl
fn idle() {}

fn abs(x: i64) -> i64 {
    if x < 0 { return -x; }
    x
}
```

函数体、方法体、闭包和临时回调的最后一个表达式可以省略 `return` 和分号。此时表达式只求值一次，按声明的结果类型检查。显式 `return x;` 仍须带分号，适用于提前退出。

- `fn answer() -> i64 { 42 }` 合法。`fn answer() { 42 }` 返回类型不匹配。
- `fn answer() -> i64 { 42; }` 非法。分号结束语句，丢弃非 void 结果须显式写 `let _ = expr;`。
- `if … else`、`match`、`try` 和带结果的 `loop` 可以作为尾表达式。`while`、`for` 和普通嵌套语句块不产生尾值。

### 直接尾递归

```tyl
fn sum(n: i64, acc: i64) -> i64 {
    if n < 1 { return acc; }
    sum(n - 1, acc + n)
}
```

编译器默认将直接调用自身并立即返回结果的指令序列改写为循环。上例与显式写出 `return sum(n - 1, acc + n);` 效果相同。实参按原顺序求值，再同时更新形参。优化后每次迭代复用当前帧，调用栈只保留这一帧。参数复制与回跳按生成的指令消耗 fuel。无限尾递归仍会触发 `OutOfFuel`。

相互递归、调用后还要计算的表达式（如 `n * fact(n - 1)`）、返回前需要执行 `defer` 或取消任务的路径保留普通调用。优化受寄存器、代码及验证预算限制。需要保证固定栈深时请使用显式循环。

## 循环与标签

`loop { ... }` 无条件重复执行。没有可达的退出该循环的 `break` 时，控制流不会落到循环之后，函数无需添加占位返回值。空循环仍消耗 fuel。`while` 和 `for` 按可能零次执行检查返回路径。

```tyl
fn find_pair(target: i64) -> Option<i64> {
    'search: loop {
        for x in 1..10 {
            for y in 1..10 {
                if x * y == target {
                    break 'search Option::<i64>::Some(x * 10 + y);
                }
            }
        }
        break Option::<i64>::None;
    }
}
```

- `loop`、`while` 和 `for` 均可加标签。单引号与 ASCII 标识符紧邻，标签声明以冒号结尾。标签使用独立命名空间，不能使用关键字或单独的下划线。`loop` 现在是关键字，原有同名变量和函数需改名。
- 不带标签的 `break;` 和 `continue;` 作用于最近的循环。`break 'search;` 退出指定循环，`continue 'search;` 开始指定循环的下一次迭代。对 `while` 会重新判断条件，对 `for` 会推进迭代器。
- 标签只在循环体内可见，不跨函数、闭包或临时回调。内层循环不能重用仍有效的标签。离开循环后可复用同名标签。
- `loop` 可作为表达式。写 `let x = loop { break 42; };` 可将结果绑定到 x。循环体中的表达式不会自动退出循环。显式的 `break expr;` 只在执行该路径时求值一次。`break 'search expr;` 把值交给外层同名的 `loop`，可从内层 `while` 或 `for` 发起。
- 同一个循环的退出值必须同型。上下文能约束整数宽度，例如 `let x: u8 = loop { break 42; };`。不带值的 `break;` 对应 void。丢弃非 void 结果要写 `let _ = loop { break 42; };`。
- `while`、`for` 仍是语句，跳出它们的 `break` 不可携带值。`continue` 也不接受值。见[多层跳转](../examples/loops.tyl)和[带值搜索](../examples/search.tyl)。

## 函数可见性

Tyle 只使用 `pub` 标记公开入口。写法为 `pub fn`，函数属性在前，如 `#[pure] pub fn`。普通函数默认仅供脚本内部和受信任的底层宿主使用。新 [Rust 强类型 API](BINDINGS.md) 的函数查找和具名回调只接受公开函数。顶层和内联 module 的具体函数和常量可写 pub。公开常量供其他包引用，不进入宿主函数表。[多文件项目](MODULES.md) 还支持类型、字段及方法的包间可见性。泛型、尾随块函数与 import 不能标 pub。

```tyl
fn adjust(x: i64) -> i64 { return x + 1; }
pub fn run(x: i64) -> i64 { return adjust(x); }
```

已有 CLI main 和底层 Vm::call、按索引调用、Task 入口保持原有访问范围。pub 不构成宿主安全隔离。脚本调用 Rust 须声明 import 并由宿主授权。Rust 侧的 `#[tyle::export]` 是绑定生成宏。Tyle 源码不增加 export 关键字。跨包类型、字段与方法的可见性规则仍属于[包管理草案](MODULES.md)。

## 局部绑定

`let x = 1;` 声明不可重新赋值的绑定。`let mut x: i64 = 1;` 允许之后对 x 同型赋值。两种写法都必须初始化，类型标注可省略。丢弃结果仍写 `let _ = expr;`。

### 按值传参和共享引用（Preview）

普通参数按值传递，默认只读。`fn increment(mut n: i64)` 允许在函数内修改 n 的局部副本。调用时写 `increment(n)`，返回时调用方的变量保持原值。此前的 `increment(mut n)` 已移除。要修改调用方的值，声明 `&mut T` 参数并传入 `&mut n`。

```tyle
fn increment(mut n: i64) -> i64 {
    n += 1;
    n
}

fn bump(p: &mut i64) {
    p.* += 1;
}

fn main() -> i64 {
    let mut count = 20;
    let next = increment(count);
    bump(&mut count);
    count + next
}
```

- `&x` 始终生成只读引用 `&T`，即使 x 是可变绑定。只有可写位置才能使用 `&mut x`，结果为 `&mut T`。可写引用能传给只读参数，反向转换禁止。类型名也能用作值，例如 `type_of(&mut count) == &mut i64`。
- `let p = &mut count;` 允许通过 `p.* += 1;` 修改 count，p 本身不能重新赋值。引用由 GC 管理，允许同时持有多个可写引用，允许从函数返回，没有独占借用和生命周期标注。
- 用 `p.*` 读取值，用 `p.* = value;` 写入。引用可从函数返回，或用 `[p = &x]` 捕获。多次取址、原变量和已有引用共享更新。循环中每次执行的声明都有独立存储。
- `&user.name` 和 `&user.tags[i]` 可以引用字段、Vec 和 Array 元素。下标只求值一次，引用跟随根变量的当前值，重新赋值或缩短数组后访问原下标仍会检查边界。VM 最多记录 64 层路径。常量、字面量、临时值和 Map 元素不可取址。
- `Ref(x)` 创建独立可写存储。复制引用会共享存储。引用非空，可缺失的引用写作 `Option<&T>`。不支持指针算术和整数转指针。
- Ref 不能跨 Isolate 发送。`#[pure]` 函数禁止创建、读取或写入 Ref。普通 Ref 不自动触发 Signal 通知。

### 字段和引用接收者（Preview）

```tyle
struct User { name: str, age: i64 }

impl User {
    fn birthday(&mut self) {
        self.age += 1;
    }
}

fn main() -> i64 {
    let mut user = User { name: "Alice", age: 41 };
    let alias = &mut user;
    alias.name = "Bob";
    user.birthday();
    alias.age
}
```

- 可变结构体绑定允许直接修改字段。通过 Ref 访问字段和方法会自动解引用。普通参数和返回值没有从 `&mut T` 到 `T` 的隐式转换。Ref 自带方法优先。
- 具体脚本方法可以声明只读的 `&self` 或可写的 `&mut self`。调用时支持自动取址，可写接收者要求可写存储。值接收者在求值实参之前复制，引用接收者能看到实参求值过程中的更新。引用接收者中的修改立即可见。
- 支持嵌套写入，例如 `panel.theme.size += 1;`。接收者只求值一次，复合赋值先读取目标字段，右侧成功后更新该字段并保留其他字段的新值。发生 Trap 时，之前已完成的写入仍然可见。

[配置加载示例](../examples/references.tyl)用 `load(data, &mut config)` 接收解析结果，并从函数返回指向同一配置的引用。

## 容器操作

| 类型 | 长度和存储 | 初始化示例 |
| --- | --- | --- |
| `Vec<T>` | 动态长度，堆上保存，`push` 返回新值 | `let xs: Vec<i64> = [1, 2];` 或 `Vec::<i64>()` |
| `Array<T, N>` | 长度属于类型，按值内联存储 | `let rgb: Array<u8, 3> = [1, 2, 3];` |

没有目标类型时，`[1, 2]` 推导为 `Vec<i64>`，重复形式 `[0; 2]` 推导为 `Array<i64, 2>`。显式的参数、返回值或局部类型可以为字面量指定容器。已有的 Vec 和 Array 之间没有隐式转换。空字面量 `[]` 需要 `Vec<T>` 上下文。列表按源码顺序求值，`[expr; N]` 只求值一次，再复制所得的值。紧接参数列表的 `[x] |i| x[i]` 仍表示显式捕获闭包。

定长数组和重复初始化的 N 可以是十进制字面量或模块级 `i64` 常量，范围为 1 到 256。每个编译单元最多使用 32 个不同的命名长度。嵌套值还受 VM 内联布局限制，定长数组最多 256 个载荷槽，另用一槽保存内部标签。普通结构体及枚举连同标签最多 256 槽。

`xs[i]` 直接读取元素，`xs.get(i)` 返回 `Option<T>`。两种数组使用从零开始的 `i64` 索引，支持 `len()` 和迭代。定长数组的字面量索引越界在编译时报 E262，其余越界读写触发 Bounds。定长数组不支持增删。完整程序见[示例](../examples/arrays.tyl)。

Vec 和 Array 都按值传递。可变绑定支持下标赋值和复合赋值，下标只求值一次。通过 `&mut` 取得可写引用后，写入会更新原变量。复制容器时，元素中已有的引用仍指向同一份存储。

```tyl
fn main() -> bool {
    let a = [1, 2];
    let mut c = a;
    c[0] = 42;
    let before = c;
    let p = &mut c;
    p[0] = 100;
    a[0] == 1 && before[0] == 42 && c[0] == 100
}
```

VM 可以共享尚未修改的存储。当前下标写入会复制路径上的容器，成本随容器长度增长。

```tyl
fn main() -> i64 {
    let scores = Map::<str, i64>{"Ada": 40, "Lin": 2,};
    let names = scores.keys();
    let values = Vec::<i64>().push(scores[names[0]]).push(2);
    values.iter().sum()
}
```

Map 字面量用 `Map::<K, V>{key: value, ...}`，允许空表和尾随逗号。已知目标类型时可以简写成 `.{...}`。例如下面的 `key` 会读取变量，字符串键需要引号。

```tyl
fn scores(key: str) -> Map<str, i64> {
    let extra: Map<str, i64> = .{"bonus": 2};
    .{key: 40, "total": 40 + extra["bonus"]}
}
```

Map 的键直接写表达式，例如 `.{target.triple: source}`。`[key]` 表示单元素列表，`keys[i]` 表示取下标。

每项先求键再求值，按书写顺序各执行一次。重复的整数、布尔、字符串或字节串字面量键会报 E271。计算出的键发生冲突时，后值覆盖前值，保留首次插入的位置。空表也可以写成 `Map::<K, V>()`。

外层类型可以逐层传给 Map 的值、列表元素、元组成员和 `if` 分支。如果首个列表元素或 `if` 的首个分支使用 `.{...}` 或简写变体，编译器还可以从后续列表元素或 `else` 末尾的显式构造器获取类型。只读取构造器类型，不改变求值顺序。全部使用简写且没有外层类型时，仍需提供类型标注。

```tyl
struct Mirror { priority: u8 }

fn mirrors(local: bool) -> Vec<Mirror> {
    let primary = if local { .{priority: 1} } else { Mirror { priority: 2 } };
    let fallback = [.{priority: 3}, Mirror { priority: 4 }];
    [primary, ..fallback]
}
```

[SDK 配置示例](../examples/sdk_config.tyl) 使用普通入口 `pub fn configure(target: Target) -> SdkResult`，其中 `type SdkResult = Result<Sdk, str>;`。找不到平台时，`?` 将错误返回给调用者。运行 `tyle run examples/sdk_config.tyl` 会调用示例中的 `main` 检查 Linux 配置，不会下载文件。

在 VM 中可以通过 `..` 组合配置。每个表达式按从左到右的顺序求值一次。Vec 展开同型 Vec，定长 Array 和重复初始化不接受展开。Map 可在任意位置展开同型表，冲突时后值覆盖前值，保留首次插入顺序。显式写两次同一个字面量键仍报 E271。结构体的 `..base` 仍放在最后，只补全缺少的字段。

```tyl
fn main() -> bool {
    let common = ["src", "tests"];
    let inputs = [..common, "build.rs"];
    let base: Map<str, str> = .{"RUST_LOG": "warn"};
    let env: Map<str, str> = .{..base, "RUST_LOG": "debug"};
    let pattern = r"^src/\d+\.tyl$";
    let template = r#"{"home": "${HOME}"}"#;
    inputs.len() == 3 && env["RUST_LOG"] == "debug"
}
```

原始字符串允许换行，保留反斜杠和 `${...}` 文本。引号两侧的 `#` 数量须一致，最多 255 个。

`xs.len()` 返回元素数。`xs.push(value)` 和 `m.put(key, value)` 返回新容器，原值保持不变。`m.keys()` 按首次插入顺序返回键。覆盖同一键不会改变顺序。`Vec`、`Array`、`bytes` 和 `Map` 的 `get` 都返回 Option，负下标、越界及缺键得到 None。`m.entry(key)` 与 `m.get(key)` 等价。`m[key]` 缺键会触发 Bounds。

`xs.content_eq(other)` 按顺序比较两个同型 Vec。`m.content_eq(other)` 按键和值比较同型 Map，忽略插入顺序。元素或值须可比较。比较按实际执行的循环和查找扣 fuel，遇到首个差异即停止。

## 名称与路径

- 模块目前只有一级。模块、类型（含透明别名）、函数、常量和导入在同一声明空间内检查重名。声明顺序不决定优先级。普通局部绑定可以在内层词法块中遮蔽外层局部绑定，同一作用域不能重复绑定。参数、循环、模式和 Lambda 的绑定也受名称检查。
- `E::name` 唯一指向枚举变体，`value.name` 属于值上的字段访问，`type_info(E).name` 请求类型名称。`type_info(t).fields`、`type_info(t).variants` 和 `type_info(t).methods` 返回只读 JSON 描述。方法按名称排序，每项包含 name、signature、imported 和 no_suspend。描述包含声明和继承的方法，不含内建容器操作。描述可能包含私有名称，不授予调用权限。这里的 `type_info` 只支持这四种查询，不能把中间描述对象保存到变量中。
- 类型值仍可通过 `type_of(expr)` 获得，实参求值一次。运行时类型值不能成为静态标注。`type Name = ...;` 在编译期确定类型。普通 `#[pure]` 调用允许在预算内提前执行，类型计算要求成功。

## 常量

```tyl
#[pure] fn square(x: i64) -> i64 { x * x }
const SIZE = square(16);
const KIND: type = i64;
type Scalar = KIND;

fn offset(index: Scalar) -> Scalar {
    const HALF = SIZE / 2;
    let position = index + HALF;
    position
}
```

- `const` 是保留字。模块常量允许前向引用，局部常量遵循词法作用域，可使用先前可见的常量。不可依赖参数、运行时局部绑定、宿主导入或未标记为 `#[pure]` 的脚本函数。初始化表达式内不能再声明常量或直接返回到外层函数。
- 常量可以保存类型值。需要静态名称时，在模块级显式写 `type Scalar = KIND;`。创建新布局仍使用 `type` 声明。
- 即使常量未被使用，除零、溢出、求值耗尽预算和直接循环依赖也会使编译失败（E257）。每次初始化最多使用 4096 fuel、16 帧、1024 槽、128 个堆对象和 65536 字节堆空间。单次模块生成最多 128 个常量，包含局部常量和泛型实例中的声明。
- 数值、布尔和类型值直接写入指令。字符串和字节串保存为字面量。结构体、枚举、数组和映射等按值重建，运行时仍需支付构造和存储开销。每个结果的重建最多使用 256 个寄存器，复合值深度上限为 32。字面量快照和展开共享 1 MiB 预算。闭包和宿主句柄不能作为结果。

## 调用、推导与执行

1. 根据签名和调用位置的预期结果收集初始约束。实参共享同一初始上下文。对无后缀的直接数值字面量及其单次取负，先保留可选的表示，再合并其余实参给出的类型证据。
2. 若约束要求 f32 或 f64，整数必须能精确表示。没有其他约束时整数默认为 i64。设 `same<T>(a: T, b: T)`，则 `same(1, 2.0)` 和 `same(2.0, 1)` 均选 f64。若 `let n = 1;`，则 `same(n, 2.0)` 与反序均失败。允许显式写 `f64(n)` 接受舍入。
3. 类型检查只做局部求解。推导不会回看后面的语句，也不跨任意嵌套调用反向搜索。例如内层 `empty()` 若无法独立推导，使用 `empty::<i64>()`。泛型模板定义时检查形参和简单局部重名、可确定的未知调用及部分字面量类型错误。依赖类型实参的检查和完整函数体检查发生在实例化时。库测试可用具体调用覆盖每种预期组合，例如 `#[test] fn identity_i64() -> bool { identity::<i64>(42) == 42 }`。
4. 实参的执行顺序始终是源码顺序。类型选择不会把后一个实参移到前面。二元运算保持同型，`1.0 + 1` 仍被拒绝。字段构造按书写顺序求值，按声明顺序布局。
5. 所有能退出函数的路径都要返回，保守视 `while` 和 `for` 为可能零次执行。`?` 在兼容的 Option / Result 上传播失败。`let _ = expr;` 不绑定变量，也不会吞掉陷阱。当前没有通用表达式语句。

## 结构化接口

- `interface Draw { fn draw(scale: i64) -> i64; }` 声明一组方法。具名结构体、枚举和 opaque 类型都可实现方法。例如 `impl Button { fn draw(self, scale: i64) -> i64 { return self.width * scale; } }`。接口只列出调用者传入的参数，显式写接收者会报 E235。具体实现选择 `self`、`&self` 或 `&mut self`。方法名、参数顺序、参数类型和返回类型必须精确匹配，参数名可不同。普通字段和自由函数不计入方法集。
- `interface Widget: Draw + Visible {}` 合并方法集。同名要求合并时检查类型、挂起约束、公开参数名及默认值。匹配的方法去重，冲突、继承环和最终方法集为空都报错。接口可以暂时没有具体实现。一个类型可自动满足多个接口。在结构体或枚举上可写单个 `#[implements(Widget)]`，即使没有使用点也检查。
- 接口支持类型参数、组合和依赖于其他类型参数的约束，例如 `interface Source<T>: Reader<T> { fn ready() -> bool; }` 和 `fn read<T, S: Source<T>>(source: S) -> T { source.read() }`。实现断言也可写为 `#[implements(Source<i64>)]`。
- 转为接口时，值 T 提供 `self` 方法，`&T` 还提供 `&self` 方法，`&mut T` 提供全部三种方法。具体方法使用可写接收者时传入 `render(&mut widget)`。接口保存同一个引用，复制接口或转为父接口后仍共享状态。
- 内置接口 `Iterator<T>` 声明 `fn next() -> Option<T>;`。[Counter 示例](../examples/iterator.tyl) 使用 `fn next(&mut self)`。直接遍历值时循环拥有独立的游标副本，遍历 `&mut counter` 或包含该引用的接口时推进原游标。遇到 None 停止。自定义游标不支持 `.rev()`。
- `widget: Draw` 接受满足 Draw 的具体值或方法集包含 Draw 的接口值。接收者和各实参按源码顺序求值一次。支持 `Vec<Draw>`，不做数组类型之间的隐式转换。接口值没有 null 状态。
- `fn show<T: Draw + Visible>(x: T) -> T` 保留 T，约束在显式或推导出的类型实参实例化时检查。沿用既有泛型的按需检查规则。无须标注分发方式。
- `implements(t, Draw)` 返回 bool，可用于 `#[pure]`。首参可为运行时类型值，第二参须为静态已知的接口类型值。`type_of(widget)` 返回寄存器声明类型，接口参数在函数体内仍为接口类型。
- `void` 使用无字段结构体表示。返回 void 的函数和方法可用 `return;` 或自然结束，调用可单独写成语句。其他结果仍须使用或显式丢弃。
- 实例方法和普通函数一样可以挂起。保留迭代器终结操作 `sum` 和 `fold`。没有默认方法、关联类型或运行时注册实现。方法尚不能标注纯度，纯函数不允许调用它们。

见[完整示例](../examples/interface.tyl)与[正反例测试](../crates/compiler/tests/interface.rs)。

## 枚举构造

```tyl
fn select(valid: bool) -> Result<Option<i64>, str> {
    if !valid {
        return .Err("invalid");
    }
    .Ok(.Some(42))
}
```

编译器从已知返回类型、绑定标注、赋值目标、函数参数或字段类型确定枚举。嵌套载荷逐层检查。具名载荷要写全没有默认值的字段，例如 `let event: Event = .Data { value: 42 };`。没有预期枚举时，`let x = .Some(42);` 报 E258，改为 `let x: Option<i64> = .Some(42);` 或写完整路径。编译器不会按变体名搜索所有枚举。

## 具名字段和结构体更新

有明确的结构体类型时，可用 `.{ ... }` 省略类型名。变量标注、赋值目标、函数返回值、形参、外层字段和已知的容器元素类型都可以提供上下文。

```tyl
struct ButtonOptions {
    width: i64 = 120,
    disabled: bool = false,
}

fn width(options: ButtonOptions = .{}) -> i64 {
    if options.disabled { return 0; }
    options.width
}

fn main() -> bool {
    let primary: ButtonOptions = .{ width: 160 };
    width() == 120 && width(.{ width: 180 }) == 180 &&
        width(.{ disabled: true, ..primary }) == 0
}
```

嵌套写法如 `let b: Button = .{ options: .{ width: 160 } };`。编译器逐层使用声明的字段类型。`let b = .{ width: 160 };` 缺少上下文，报 E258。即使当前只有一个结构体含有该字段，也不会按字段查找类型。`..base` 用于补值，仍需提供目标类型。枚举使用 `.Variant { ... }`，模式匹配继续写明结构体名。

构造结构体或枚举具名变体时，可以用同名变量初始化字段。`Point { x, y }` 等同于 `Point { x: x, y: y }`。字段名和类型仍须匹配。

```tyl
struct Prefs { size: i64, wrap: bool }

fn resize(old: Prefs, size: i64) -> Prefs {
    Prefs { size, ..old }
}
```

结构体构造末尾可用一次 `..表达式` 补齐其余字段。基值必须是同一结构体类型，原值保持不变。显式字段按源码顺序各求值一次，随后基值求值一次，即使已写全字段也一样。禁止重复字段、未知字段和跨包复制私有字段。枚举变体不支持基值更新。

## match 模式简写

```tyle
fn extract_value(x: Result<Option<i64>, str>) -> i64 {
    return match x {
        .Ok(.Some(n)) => n,
        .Ok(.None) => 0,
        .Err(_) => -1,
    };
}
```

- 每层的 `.变体` 只在当前被匹配的枚举类型中查找。上例的 `.Ok` 来自 Result，`.Some` 来自 Ok 的载荷 Option。也可保留完整的 `Option::<i64>::Some(n)`。构造规则见[枚举构造](#枚举构造)。
- 枚举具名载荷和结构体模式都允许同名绑定。`.Done { code, .. }` 在 [Build 示例](../examples/build.tyl) 中等价于 `Build::Done { code: code, rebuilt: _ }`。重命名写 `.Done { code: n, .. }`。绑定只在该分支的守卫和结果中可见。
- `..` 只能出现在具名模式末尾，忽略的字段按通配符参与穷尽检查。未写 `..` 时必须列出全部字段。重复字段、未知字段、`.Done { .., code }` 和 `.Some(..)` 均报错。

## 可选状态

```tyle
#[state]
struct AppState { count: i64 }

#[pure]
fn init() -> AppState { return AppState { count: 0 }; }
```

宿主可选择保留一个非泛型结构体。字段限数值、bool、str 和 bytes。每次装载先运行 init，热重载时再覆盖同名同型字段。新增字段使用初值，删除字段丢弃，改名按删除和新增处理。状态类型改名或同名字段变型时拒绝热重载。需要重置时直接重新 load。没有全局变量、迁移脚本或栈快照。

## 有栈协程

```tyle
fn double(n: i64) -> i64 {
    yield n;
    return n * 2;
}

fn main() -> i64 {
    let first = double(10);
    yield;
    return double(first + 1);
}
```

普通调用在同一协程的 VM 栈上执行。遇到 `yield;`、`yield expr;` 或等待宿主请求时，VM 保存整个调用链。恢复后从暂停点继续。独立的 yield 语句只向宿主发送可选值。只有显式的 `spawn` 语句才启动另一条协程。

需要宿主回复时，用带显式类型的局部绑定。请求和回复的类型相互独立。省略请求值时写 `let event: Event = yield;`。支持 `let mut`。回复类型可以是泛型参数或接口。每个暂停点只接收一个值。

```tyle
fn exchange<T>(request: T) -> T {
    let reply: T = yield request;
    reply
}

interface Number { fn number() -> i64; }
struct Score { n: i64 }
impl Score { fn number(self) -> i64 { self.n } }

fn main() -> i64 {
    let score: Number = yield Score { n: 40 };
    score.number() + exchange(2)
}
```

宿主原样回传两次请求时，结果为 42。泛型实例化决定每次回复的具体类型。接口接受对应的接口值，也接受当前模块已登记的具体实现。绑定需要运行时类型，不能用精确类型值标注 `Type<T>`。暂不支持在任意表达式中嵌入 `yield`。

`spawn` 和 `yield` 是关键字。见 [Rust 驱动示例](embedding.md#协作式任务)。

### 挂起效果

```tyle
#[suspend] import fn lookup(key: str) -> i64;

fn load() -> i64 { return lookup("answer") + 1; }

#[no_suspend]
fn draw_width(n: i64) -> i64 { return n * 2; }
```

- 普通 import 必须同步返回。只有标注 `#[suspend]` 的导入可以请求宿主稍后提供结果，必须单独授权。宿主可以立即返回，也可让出当前协程，见[宿主协议](RUNTIME.md#可挂起的宿主调用)。
- `#[no_suspend]` 禁止直接或间接 yield、调用可挂起导入和使用 spawn、scope 或执行等待。编译器根据调用图传播效果，覆盖递归、已实例化泛型和接口分发。纯函数、使用 `#[noescape]` 参数的临时回调模板与其内联块自动遵守这项限制。调用前的普通实参在外层上下文求值。
- 接口方法若要求不挂起，接口和脚本实现都写 `#[no_suspend]`。同步导入方法自动满足这一要求，也可以显式标注。未标注的接口方法按可能挂起处理。这个检查不保证宿主回调耗时有界，宿主仍需避免阻塞。
- `#[no_suspend] fn bad() -> i64 { return load(); }` 会报 E234，即使 lookup 在一次具体执行中立即返回。

## defer 资源清理

[完整示例](../examples/defer.tyl) 依赖宿主授权的同步导入。下面的块先执行 release(2)，返回函数时执行 release(1)。

```tyl
import fn release(id: i64);

fn main() -> i64 {
    let mut id = 1;
    defer release(id);
    id = 2;
    if id == 2 {
        defer release(id);
        return 42;
    }
    0
}
```

- `defer f(args);` 在执行到该语句时从左到右求值，按值保存参数。也可写 `defer w.close();`，先保存接收者，再求值实参。目标限定为同步、返回 void 的宿主导入函数或导入方法，含接收者最多四个参数。不允许在纯函数中使用。开启输入录制时拒绝链接含 defer 的模块。
- 每个词法块在退出时逆序执行本块登记的清理。先求返回值或尾表达式，再执行清理。return、break、continue、带标签退出和 `?` 都只清理实际退出的作用域。循环按每次迭代登记和释放。yield 和挂起保留登记。
- 登记时预扣导入费用和参数计费。超出 fuel 的登记不会生效，先前登记的清理仍会尝试执行。正常退出的清理指令也消耗 fuel。清理回调报错时终止脚本，继续尝试剩余清理，保留首个错误。
- 同一任务组所有帧共享 16 个登记位置，递归或并发超限触发 DeferLimit。正常执行时各帧独立清理。发生 Trap 或宿主丢弃未完成任务时，在回滚堆之前按全组登记的逆序尝试剩余回调。取消时无法返回清理错误。回调执行的外部操作不会回滚。
- 宿主须保证清理有界、不会挂起或 panic，最好不依赖额外的脚本堆分配。清理参数是 GC 根。进程终止、宿主强制遗忘任务和宿主代码崩溃不提供清理保证。脚本有权直接或多次调用已授权导入，宿主仍须校验资源所有权和句柄有效性。

见[退出与故障测试](../crates/compiler/tests/defer.rs)和[两后端的 fuel 对照](../crates/wasm/tests/differential.rs)。

## Sendable

编译器为每个类型自动推导能否在同一模块的不同 Isolate 间按值传递。Rust 宿主通过 `Registry::is_sendable` 查询，通过 [消息路由](embedding.md#isolate-与消息传递) 连接公开函数。普通函数和同堆的 `spawn` 不需要标注。

```tyl
struct Update { label: str, rows: Vec<i64> }

#[sendable]
pub fn prepare(n: i64) -> Update {
    Update { label: "rows", rows: Vec::<i64>(n, n + 2) }
}

#[sendable]
pub fn apply(update: Update) -> i64 {
    update.rows[0] + update.rows[1]
}
```

`#[sendable]` 是可选的函数签名断言。它在编译期检查具体函数的每个参数和返回类型，失败报 E266。它不授权调用、不启动线程，也不保证函数纯度。没有断言时，宿主建立路由仍会检查实际跨堆的消息类型。脚本不能手动覆盖推导。

- 数字、bool 和本模块的 type 值直接复制。type 只传递类型身份。str、bytes 和 atom 复制内容，atom 在接收堆重新驻留。
- 结构体、元组、枚举、Array、Vec 和 Map 按组成类型递归推导。所有字段、变体、键和值都必须可传递，即使实际值为空或只用到一个变体。Option 与 Result 遵守枚举规则。
- Channel、Ref、opaque、接口值与闭包不可传递。Signal 和持有宿主句柄的组件也受此限制。共享 Rust 对象的 Arc 绑定不提供跨堆传递权限。

## spawn 并发语句

```tyle
fn worker(id: i64) {
    yield id;
    yield id + 10;
}

fn main() -> i64 {
    spawn worker(1);
    spawn worker(2);
    yield 0;
    return 42;
}
```

- `spawn f(args);` 的目标必须是返回 void 的具名函数。实参从左到右求值一次，按值拷贝到子任务的独立帧。泛型目标需要显式类型实参。启动语句不产生句柄。
- 启动把子任务放到就绪队列末尾，父任务继续执行。`yield` 将当前任务排到队尾，选择队首运行。任务结束时也会选择队首。普通调用不会主动切换，等待宿主响应时会让其他协程继续运行。组内任务共享堆，采用单线程协作式调度。宿主可以用[时间片](RUNTIME.md#宿主时间片)暂停整个任务组，恢复时沿用原来的调度顺序。
- 单次宿主调用构成一个任务组。即使入口函数先返回，仍须等所有子孙任务结束才交付结果。任何任务的 Trap 都会中止整组。丢弃未完成的宿主迭代器取消整组。
- 通过寄存器 VM 的 `Vm::task` 可按序观察示例中的 0、1、2、11、12 和最终结果 42。CLI 只输出 42。Wasm 后端拒绝含 Spawn 指令的模块。见[工作区规则](RUNTIME.md#并发任务组)。

### Task<T> 与 Channel<T>

`let job = spawn f(args);` 启动一个返回 T 的具名脚本函数，也可以显式标注 `let job: Task<T> = spawn f(args);`。调用 `job.join()` 等待并取出返回值。函数可返回普通值、void 或 Result。子任务的 Trap 会中止整组。退出作用域会释放句柄，已启动的脚本任务仍须完成。

```tyle
fn worker(progress: Channel<i64>) -> i64 {
    progress.send(40);
    2
}

fn main() -> i64 {
    let progress = Channel::<i64>(0);
    let job: Task<i64> = spawn worker(progress);
    let message = progress.recv();
    message.unwrap_or(0) + job.join()
}
```

- `Channel::<T>(capacity)` 接受非负 i64。容量为零时发送和接收双方同时就绪才能交接。正容量使用有界 FIFO，满时发送方等待，空时接收方等待。传参和赋值共享同一通道。通道不能跨 Isolate 传递。
- `send(value)` 接受 T，返回 void。`recv()` 返回 Option<T>。`close()` 关闭发送端，接收方读完缓冲后得到 None。重复关闭、关闭后发送或关闭时仍有等待中的发送都会触发 ChannelClosed。
- `join()`、`send()` 和 `recv()` 只挂起当前任务。没有可运行任务或可唤醒任务的宿主请求时，仍有本地等待会触发 Deadlock。脚本可用 `select` 的 `else` 做非阻塞探测。
- 当前限寄存器 VM。运行 `cargo run -q -p tyle-cli -- run examples/channels.tyl` 查看[混合等待示例](../examples/channels.tyl)，输出 42。

### scope 与取消

`spawn` 是启动任务的唯一关键字。原来的 `task` 可以作为变量名。`scope` 仅在后接块时表示结构化并发。

```tyle
fn worker(value: i64) -> i64 {
    yield;
    value
}

fn main() -> i64 {
    scope {
        let task = spawn worker(42);
        let backup = spawn worker(0);
        backup.cancel();
        let fallback = backup.try_join().unwrap_or(0);
        task.join() + fallback
    }
}
```

- `scope` 可作为语句或表达式。尾表达式先求值，离开块前再等待其中启动的脚本任务及后代。没有尾表达式时结果为 void。嵌套作用域不等待外层已有的任务。跨出作用域的 `return`、`?`、`break` 和 `continue` 同样经过清理和等待。句柄不能逃逸。
- `h.cancel()` 返回 void。它取消未完成的任务及其仍在运行的后代，移除挂起的等待并执行已登记的 defer。重复取消未消费的句柄无害。任务已完成时保留原结果。
- `h.try_join()` 返回 `Result<T, TaskError>`，取消对应 `.Err(TaskError::Cancelled)`。普通 `join()` 会将取消传播给调用任务，传播到入口时宿主收到 T022。两种等待都消费句柄，重复使用触发 InvalidHandle。Trap 始终中止整个任务组。若 T 本身为 Result，外层 Result 只表示任务是否取消。
- `select` 可写 `r = h.try_join() => ...` 显式处理取消。落选的已绑定任务仍然存活，可以调用 `cancel()`。参见[可运行示例](../examples/scope.tyl)。

## select 多路等待

`select { ... }` 同时等待多个操作，只执行一个分支。这里的 `select` 是上下文关键字，已有的 `fn select(...)` 和普通调用仍然可用。候选可以混用直接的 `#[suspend]` 导入调用、局部任务句柄（`x = job` 或 `x = job.join()`）、`x = ch.recv()` 和 `_ = ch.send(value)`。未选中的通道操作不会收发消息。同一轮中的发送和接收不能相互配对。宿主负责提供计时器、网络和取消等能力。

```tyle
#[suspend] import fn read() -> str;
#[suspend] import fn tick() -> i64;

fn main() -> str {
    let message = spawn read();
    loop {
        select {
            text = message => break text,
            n = tick() => { yield n; },
        }
    }
}
```

执行 `cargo run -q -p tyle-compiler --example select` 运行[完整宿主示例](../crates/compiler/examples/select.rs)。第一次计时器就绪，原来的读取操作会保留到下一轮。

- 每个分支用 `名称 = 操作 => 结果`，用 `_` 忽略结果。名称只在该分支可见，绑定不可变。候选操作的结果类型可以不同，各分支最终产生的值必须同型。分支支持表达式、块、`break` 和 `continue`。块内可以提前返回。
- 作为语句使用时，正常结束的分支应返回 void。作为表达式使用时可以写 `let n = select { x = tick() => x, else => 0 };`。至少要有一个操作，`else` 只能出现一次且放在最后。
- 先按源码顺序求各调用的实参，每个实参只求值一次，再按源码顺序登记临时请求。参数里的普通调用仍可能挂起。多个操作同时就绪时，同一 VM 的同一处 `select` 从上次胜者的下一项开始轮询。若全部未就绪，有 `else` 就立即执行它，否则挂起当前协程。其他协程可继续运行。
- `let h = spawn read();` 登记一次宿主请求。Rust Future 由宿主驱动，在参与等待时轮询。未选中的句柄可继续等待，选中后即消费，再次等待会触发 InvalidHandle。同一轮不能重复使用一个句柄。句柄只能用于当前作用域内的等待，不能复制、捕获、传参或返回。在显式 scope 内退出绑定所在块时等待未取消的宿主请求，其他情况下退出绑定所在块时释放请求。
- 未选中的临时 Future 会被丢弃，手动请求 ID 会失效。宿主已产生的副作用无法撤销。若需要保留请求，先用 `let h = spawn ...;` 绑定。普通 `spawn worker();` 的协作任务语义不变。
- `#[pure]` 和 `#[no_suspend]` 中禁止多路等待和启动请求，即使带有 `else`。需要寄存器 VM，详见[宿主请求的调度规则](RUNTIME.md#多路等待)。

## Result、try 与错误传播

`try` 是保留字。表达式 `try { 语句… 末尾表达式 }` 产生 `Result<T,E>`，末尾表达式不带分号。可在任何返回类型的函数中局部处理错误。见[完整示例](../examples/try.tyl)。

```tyl
fn sum(a: str, b: str) -> Result<i64, str> {
    return try {
        let x = json::decode(i64, a)?;
        let y = json::decode(i64, b)?;
        x + y
    };
}
```

- 末尾值类型决定 T，正常结束自动构造 Ok。末尾本身是 Result 时保留嵌套，写 `value?` 才会传播其中的 Err。
- 当成功值为 void 时，允许直接写 `execute()?;`。对 `Result<void, E>` 会传播 Err，对 `Option<void>` 会传播 None。其他成功值仍须使用或写 `let _ = execute()?;` 显式丢弃。
- `expr?` 对 expr 求值一次。Ok 解出成功值，Err 保留原错误载荷并立即结束最近的 try，跳过剩余表达式和语句。若没有 try，向最近的函数或尾随块传播。尾随回调拥有独立的返回边界。
- 没有标注的 try 要求所有传播的错误同型，成功值可以不同型。上下文可提供 `Result<T,E>` 标注。没有上下文也没有 `?` 时，编译器要求标注错误类型，例如 `let r: Result<u8,str> = try { 42 };`。
- 函数返回类型或 try 的上下文明确指定目标错误类型时，`?` 优先原样传播同型错误。若目标是用户枚举，且恰有一个单字段位置变体的字段类型与源错误完全相同，编译器用它包装错误。例如 `enum BuildError { Read(IoError), Config(str) }` 可以接收 `IoError` 和 `str`。仅包装一层，不调用转换函数。缺少匹配或出现多个匹配时报 E222。遇到歧义可写 `read().context(BuildError::Read)?`。
- `return` 仍退出函数或尾随块，`break` 和 `continue` 仍按循环标签规则跳转。try 局部声明不会泄漏。已发生的写入和宿主调用不会因 Err 自动回滚。
- try 只处理 Result。在返回 Option 的函数中仍可用 `value?` 传播 None，None 不会在 try 内隐式变成 Err。问号只作表达式后缀，类型位置仍写 `Option<T>`。同名变体的用户枚举不能替代这两个内建泛型。
- 没有异常机制。除零、越界、溢出、资源耗尽等 Trap 直接终止调用。try 不捕获 Trap，也不引入运行时栈展开。

### 创建错误与补充上下文

这组错误辅助功能处于 Preview 阶段。[端口配置示例](../examples/errors.tyl)展示了如何区分缺少配置、端口越界和读取失败。

```tyl
enum ConfigError {
    MissingPort,
    InvalidPort(i64),
    Read(str),
}

fn port(input: Result<Option<i64>, str>) -> Result<i64, ConfigError> {
    let value = input.context(ConfigError::Read)?;
    let n = value.context(ConfigError::MissingPort)?;
    ensure(n > 0 && n <= 65535, .InvalidPort(n))?;
    .Ok(n)
}

fn main() -> bool {
    port(.Ok(.Some(443))).is_ok()
}
```

内建调用 `ensure(condition, error)` 产生 `Result<void, E>`。编译器检查两个实参的类型，运行时只求值一次 bool 条件。条件为真时返回成功，条件为假时才计算错误表达式，构造 `Err(error)`。这是内建的短路规则。普通同名函数优先，遵循普通调用的实参求值规则。

- 写 `let check = ensure(n > 0, "invalid port");` 可以保存结果，之后用 `check.is_err()` 检查。单独写 `ensure(...);` 会触发未处理返回值诊断。
- 写 `ensure(n > 0, .InvalidPort(n))?;` 才会在失败时沿最近的 Result 边界传播。可从已知的错误类型推导变体，缺少上下文时写全 `ConfigError::InvalidPort(n)`。
- 要立即从函数返回错误，直接写 `return .Err(.InvalidPort(n));`。在 `try` 内，`return` 仍退出当前函数或回调，`?` 则把错误交给当前 `try`。两者都按作用域执行 `defer`，不会捕获 Trap。

| 接收者 | 写法 | 行为 |
| --- | --- | --- |
| Option | `value.context(ConfigError::MissingPort)` | 等价于 `ok_or`。错误实参立即求值，None 时构造 Err |
| Option | `value.with_context(\|\| "missing port")` | 等价于 `ok_or_else`。仅在 None 时调用无参回调 |
| Result<T, str> | `input.context("read config")` | 立即求值消息，仅在 Err 时拼接成 `read config: 原因`，保留原错误文本 |
| Result | `input.context(ConfigError::Read)` | 仅在 Err 时用指定的单字段位置变体包装原错误。字段类型必须与原错误同型，Ok 值原样保留 |
| Result | `input.with_context(\|source\| "config: ${source}")` | 等价于 `map_err`。仅在 Err 时把原错误传给回调，由回调决定新错误的类型和内容 |

`context` 和 `with_context` 返回普通 Result。需要立即传播时在调用后加 `?`。用枚举包装错误时，`context` 参数使用完整变体名，不带括号。若要补充文件名等额外字段，用 `with_context` 显式构造。见[正反例](../crates/compiler/tests/error_helpers.rs)。

### Option 和 Result 辅助方法

```tyl
fn port(config: Map<str, i64>) -> Result<i64, str> {
    config.entry("port")
        .filter(|p| p > 0)
        .ok_or_else(|| "missing or invalid port")
}

fn main() -> i64 {
    port(Map::<str, i64>()).unwrap_or_else(|_| 8080)
}
```

上例返回 8080。接收者只求值一次。普通参数立即求值，回调仅在选中对应分支时调用一次。即使运行时不会调用回调，编译器也会检查其签名和返回类型。

| 方法 | Option&lt;T&gt; | Result&lt;T, E&gt; |
| --- | --- | --- |
| `unwrap_or_else` | None 时调用 `\|\| T` | Err 时调用 `\|e\| T` |
| `or_else` | None 时调用 `\|\| Option<T>` | Err 时调用 `\|e\| Result<T, F>`，可更换错误类型 |
| `filter` | Some 时对值调用谓词，返回 false 则变为 None | 不支持 |
| `ok_or(e)`、`ok_or_else(f)` | 转为 Result，None 时用 e 或无参回调的返回值构造 Err | 不支持 |
| `ok()`、`err()` | 不支持 | 提取对应分支为 Option，另一分支得到 None |
| `flatten()` | `Option<Option<T>>` 去掉一层 | `Result<Result<T,E>,E>` 去掉一层，两层错误类型必须相同 |
| `transpose()` | `Option<Result<T,E>>` 转为 `Result<Option<T>,E>` | 反向转换 |

`transpose()` 的三组对应关系为 `Some(Ok(v)) ↔ Ok(Some(v))`、`Some(Err(e)) ↔ Err(e)`、`None ↔ Ok(None)`。这些方法均不捕获 Trap。见[回归测试](../crates/compiler/tests/stdlib.rs)。

## 宿主对象句柄

`opaque Window;` 声明一个非空、单槽的宿主句柄类型。参数和返回值直接写 `Window`，缺失值用 `Option<Window>`。透明别名保持身份。不同的 opaque 类型之间不能隐式转换。

```tyl
opaque RustWidget;
impl RustWidget {
    import fn draw(self, scale: i64) -> i64;
    fn preview(self) -> i64 { self.draw(2) }
}

fn paint(widget: RustWidget) -> i64 {
    widget.preview()
}
```

opaque 的 impl 内可同时声明宿主导入和普通脚本方法。导入方法以 `self` 开头，以分号结束。导入和脚本方法共享同一个方法集，可以满足 interface。声明导入不会授予权限，链接时宿主必须按完整名称（如 `RustWidget.draw`）和签名授权。

脚本可传参、返回、保存、获取类型和比较同型句柄。相等比较按注册身份。同一堆、同一类型内，重复传入同一份 Arc 分配或同一宿主数字键会复用存活的句柄。独立借用有各自的身份。撤销或回收后重新登记得到新身份。脚本不能构造句柄、解引用、访问地址或虚表、执行指针运算或与整数互转。宿主决定开放哪些操作。可以直接把句柄传给匹配的 Tyle interface，见[完整例子](../examples/host_widget.tyl)。

## 从配置文本构建列表

`collect()` 可以从目标 `Vec<T>` 将元素类型传给最后一个 `map`，因此回调可以使用简写结构体。前面的 `map` 仍按自己的结果推导类型。对 `Vec<str>` 调用 `join` 可以拼回文本。

```tyl
struct File { name: str }

fn files(input: str) -> Vec<File> {
    input.split(",")
        .map(|s| s.trim())
        .filter(|s| s.ends_with(".tyl"))
        .map(|s| .{name: s.strip_suffix(".tyl").unwrap_or(s)})
        .collect()
}

fn main() -> str {
    files("one.tyl, two.tyl, readme.md").map(|f| f.name).collect().join(", ")
}
```

## UTF-8 文本与二进制

`str` 是合法 UTF-8，`bytes` 可包含任意字节，两者不可变，允许内嵌零字节。两种类型都与 `Vec<u8>` 静态区分。文本相等按字节比较，不做 Unicode 规范化。

- `s.strip_prefix(prefix)` 和 `s.strip_suffix(suffix)` 返回 `Option<str>`，只移除一次完整匹配。匹配失败返回 None，空模式返回 Some(s)。
- `path::join("lib", "linux", "model.so")` 接受至少两个字符串，得到 `lib/linux/model.so`。忽略空片段。相邻片段都没有分隔符时补一个 `/`，左侧以 `/` 结尾且右侧以 `/` 开头时跳过右侧第一个 `/`。此函数只拼接文本，不解析 `..`、盘符或反斜杠，也不访问文件系统。宿主仍须检查路径权限。
- `s.len()` 对 str 和 bytes 都返回 i64 字节数。str 不支持下标或 `s.get(0)`。
- `s.bytes()` 返回共享载荷的 bytes。遍历 bytes 和 `data[i]` 得到 u8，`data.get(i)` 得到 Option<u8>，下标为 i64。按字节求和会检查 u8 溢出。需要更宽的累加器时写 `data.iter().map(|x| i64(x)).sum()`。
- `str.from_utf8(data)` 接收 bytes，返回 `Result<str, str>`。成功时共享载荷，非法输入返回 `.Err("invalid UTF-8")`。可以用 `?` 传播。验证按输入字节数预扣 fuel，资源耗尽仍为 Trap。
- `s.chars()` 是迭代器源，在 for、sum 或 fold 中消费。每项为 u32 Unicode 标量，支持 rev、filter、map 和 enumerate。枚举下标按迭代顺序从零计数。组合字符可能包含多个标量。正反向遍历均为线性时间，无中间数组。

```tyl
fn count(data: bytes) -> Result<i64, str> {
    let s = str.from_utf8(data)?;
    let n = s.chars().fold(0, |acc, _| acc + 1);
    return Result::<i64, str>::Ok(n);
}
```

[完整示例](../examples/utf8.tyl)中 `"你好🦀"` 占 10 字节，遍历得到 3 项。

## JSON 解码

`json::decode(T, data)` 要求静态已知或已经收窄的类型值及 str 输入，返回 `Result<T,str>`。JSON 格式或模式不匹配返回 Err，错误字符串目前不包含字段路径。

| Tyle 类型 | JSON 约定 |
| --- | --- |
| 数值、bool、str | 同类 JSON 标量，检查数值范围，不把字符串转成数值 |
| `Option<T>` | null 映射为 None，其他值必须匹配 T 并包装为 Some。嵌套 Option 遇到 null 只取最外层 None |
| struct 或枚举具名载荷 | 字段顺序任意，缺失的 Option 字段为 None。拒绝遗漏其他字段、多余字段和重复键 |
| `Vec<T>` | 按序解码数组，元素可以是嵌套类型 |
| `Map<str,T>` | JSON 对象，保留输入顺序，拒绝解转义后相同的键。不隐式转换其他键类型 |
| 枚举 | 无载荷变体写 `"Idle"`，单位置载荷写 `{"Count":3}`，多个位置载荷写 `{"Pair":[4,5]}`，具名载荷写 `{"Point":{"x":7}}`。对象必须只有一个变体键 |

null 只作为 JSON 输入存在。解码不执行隐式类型转换。字段规则和跨字段校验见[数据校验](#数据校验)。json::encode(value) 按相同映射返回 Result<str,str>。格式与传播的正反例见[双后端测试](../crates/wasm/tests/try_json.rs)。

## 显式捕获闭包

```tyl
fn make(offset: i64) -> fn(i64) -> i64 {
    return [offset] |n| n + offset;
}

fn main() -> i64 {
    let mut id = 20;
    let get_id = [saved = id + 1] || saved;
    id = 0;
    let add = make(get_id());
    return add(21);
}
```

- `fn(A, B) -> R` 接收 A 和 B，返回 R。零参数写 `fn() -> R`。闭包用 `f(x)` 调用，可以传参、返回、放入聚合值，也可以直接写 `make(2)(40)`。
- 当目标闭包签名已知时，可传入签名匹配的非泛型具名函数，例如 `let f: fn(i64) -> i64 = twice;`。生成的闭包没有捕获，调用仍遵守挂起与授权约束。
- 方括号声明完整捕获列表，`[]` 表示无捕获。简写 `[x]` 等价于 `[x = x]`。所有初始化式从左至右在外层作用域各求值一次，新绑定只对闭包体可见。捕获名和参数不得重复。未列出的外层局部变量不可见，顶层函数仍可用。
- 闭包捕获和闭包参数均不可重新赋值。捕获可变绑定时只保存创建时的值。不可变容器共享原有数据，opaque 复制句柄并继续受撤销检查约束。禁止 `[&x]`、`[=]` 和 `[&]`。需要共享可变数据时由宿主提供受控操作。
- 形参类型可由目标闭包类型或已知迭代元素类型推导。缺少上下文时写 `[offset] |x:i64| x + offset`。闭包体接受表达式或语句块，允许末尾表达式、显式 return 和 void。参数为空时保留 `||`。在 map、filter、fold 中直接传入显式闭包，捕获列表在进入循环前求值一次，即使输入为空。
- 仅当函数或导入标有 `#[trailing]` 且最后一个参数为可保存的闭包 时，才可写 `button("Open") [id] || { save(id); };`。同一个闭包也能作为普通实参放在圆括号内。无列表的临时块只能用于原有模板。见[可运行示例](../examples/closures.tyl)。
- 闭包体独立检查返回路径、循环和错误传播。纯函数不能间接调用闭包。挂起效果保守地合并同一签名所有可能的闭包体。当前最多 15 个参数，闭包体嵌套最多 8 层，编译阶段不构建闭包。Rust 侧保存和调用见[宿主协议](BINDINGS.md#保存带捕获的回调)。

## 块边界

`#[noescape]` 标在具体、非公开、非纯的脚本函数的最后一个参数上。签名直接写成 `fn(...) -> T`。此参数只能直接调用，不能保存、返回或跨挂起点使用。调用者传入无捕获列表的临时 lambda，可读写外层局部变量。

```tyl
fn apply(#[noescape] f: fn(i64) -> i64) -> i64 { return f(2); }
fn main() -> i64 { return apply(|x| x + 40); }
```

加上函数属性 `#[trailing]` 后还可写 `apply() |x| { x + 40 }`。编译器按调用语法解析，再检查声明是否允许。参数始终写在块外，如 `window("Settings") |ui| { ui.width }`。零参数省略竖线，保留调用圆括号。 具体类型的不可变接收者方法也支持相同的 `#[noescape]` 参数与 `#[trailing]` 标记，例如 `panel.padding(16).show() { ... }`。接收者和普通实参先按源代码顺序求值一次，然后在调用方的词法环境内静态展开闭包。此类方法不参与 interface 动态分发。

`if`、`while`、`for … in` 和 `match` 的头部遇到顶层左花括号时开始控制体。需要在头部直接使用带块调用或具名构造时，用圆括号包住完整表达式。函数参数列表内部已有边界。

以临时尾随块结束的独立函数或方法调用可省略分号，如 `row() { left(); } row() { right(); }`。显式捕获列表形式仍按普通调用处理。换行不结束表达式，调用、索引、成员访问和运算符优先续接前面的表达式。例如 `get() { 43 } - 1` 始终是减法，即使在 `-` 前换行。若下一条语句以 `(`、`[`、`-` 等可续接符号开头，必须用分号分隔。非末尾调用必须返回 `void`，丢弃其他结果仍须显式写 `let _ = ...;`。在允许尾表达式的块末尾，无分号调用仍提供块的结果。普通调用语句、绑定和显式 `return` 的分号规则不变。

`return` 退出最近的函数或尾随块。尾随块也可用末尾无分号表达式给出结果。临时块仅在调用时求值，可多次执行，不能逃逸。迭代器的表达式 Lambda 继续写在圆括号内。

## 核心文法片段（EBNF）

引号表示终结符，方括号表示可选项，花括号表示重复。Identifier、Literal、Type、Pattern、Statement 和 Expression 代表相应的词法或上层语法类别。本片段限定容易混淆的边界，语义检查另见上文。

```ebnf
Path         = Identifier, [ "::", Identifier ] ;
TypeArgs     = "<", Type, { ",", Type }, ">" ;
FnName       = Path, [ "::", TypeArgs ] ;
Argument     = [ Identifier, ":" ], Expression ;
Arguments    = "(", [ Argument, { ",", Argument }, [ "," ] ], ")" ;
Call         = FnName, Arguments, [ Trailing | Closure ] ;
PipeStage    = "|>", FnName, Arguments ;
ClosureType  = "fn", "(", [ Type, { ",", Type } ], ")", [ "->", Type ] ;
TemporaryParam = "#", "[", "noescape", "]", Identifier, ":", ClosureType ;
TemporaryLambda = "|", [ Identifier, { ",", Identifier } ], "|", ( Expression | BlockValue ) ;
Capture      = Identifier, [ "=", Expression ] ;
Parameter    = Identifier, [ ":", Type ] ;
Closure      = "[", [ Capture, { ",", Capture } ], "]",
               "|", [ Parameter, { ",", Parameter } ], "|", ( Expression | BlockValue ) ;
Interface    = "interface", Identifier, [ TypeParams ], [ ":", Bounds ], "{", { Requirement, ";" }, "}" ;
Requirement  = [ NoSuspend ], "fn", Identifier, "(", [ NamedParam, { ",", NamedParam } ], ")", [ "->", Type ] ;
Bound        = Path, [ TypeArgs ] ;
Bounds       = Bound, { "+", Bound } ;
TypeParams   = "<", TypeParam, { ",", TypeParam }, ">" ;
TypeParam    = Identifier, [ ":", Bounds ] ;
Impl         = "impl", Path, "{", { MethodHead, BlockValue }, "}" ;
NamedParam   = Identifier, ":", Type, [ "=", DefaultValue ] ;
MethodHead   = [ NoSuspend ], "fn", Identifier, "(", [ "&", [ "mut" ] ], "self", { ",", NamedParam }, ")", [ "->", Type ] ;
Assertion    = "#", "[", "implements", "(", Bound, ")", "]" ;
SuspendImport = "#", "[", "suspend", "]", ImportDefinition ;
Sendable     = "#", "[", "sendable", "]" ;
NoSuspend    = "#", "[", "no_suspend", "]" ;
Label        = "'", Identifier ;
LoopExpr     = [ Label, ":" ], "loop", Block ;
LoopStmt     = LoopExpr, [ ";" ] | [ Label, ":" ], ( "while", Expression |
               "for", ( Identifier | "(", Identifier, ",", Identifier, ")" ), "in", Expression ), Block ;
LoopJump     = "break", [ Label ], [ Expression ], ";" | "continue", [ Label ], ";" ;
DeferStmt    = "defer", ( FnName | Receiver, ".", Identifier ), Arguments, ";" ;
ScopeExpr    = "scope", Block ;
TaskStmt     = "spawn", FnName, Arguments, ";" ;
TaskBinding  = "let", Identifier, [ ":", "Task", "<", Type, ">" ], "=", "spawn", FnName, Arguments, ";" ;
SelectExpr   = "select", "{", SelectArm, { ",", SelectArm }, [ ",", "else", "=>", SelectBody ], [ "," ], "}" ;
SelectArm    = ( Identifier | "_" ), "=", SelectInput, "=>", SelectBody ;
SelectInput  = FnName, Arguments | Identifier, [ ".", ( "join" | "try_join" ), "(", ")" ] |
               Receiver, ".", ( "recv", "(", ")" | "send", "(", Expression, ")" ) ;
SelectBody   = Expression | BlockValue | "break", [ Label ], [ Expression ] | "continue", [ Label ] ;
YieldBinding = "let", [ "mut" ], Identifier, ":", Type, "=", YieldStmt ;
YieldStmt    = "yield", [ Expression ], ";" ;
Trailing     = [ "|", Identifier, { ",", Identifier }, "|" ], BlockValue ;
TryBlock     = "try", "{", { Statement }, Expression, "}" ;
BlockValue   = "{", { Statement }, [ Expression ], "}" ;
Binding      = "let", [ "mut" ], Identifier, [ ":", Type ], "=", Expression, ";" ;
Discard      = "let", "_", "=", Expression, ";" ;
Field        = Identifier, [ ":", Expression ] ;
Fields       = "{", [ Field, { ",", Field }, [ "," ] ], "}" ;
StructValue  = ( Type | "." ), "{", [ ( "..", Expression | Field, { ",", Field }, [ ",", "..", Expression ] ), [ "," ] ], "}" ;
DefaultValue = Literal | "[", "]" | ( Type, "::" | "." ), Identifier | ".", Fields ;
FieldPattern = Identifier, [ ":", Pattern ] ;
NamedPattern = "{", [ ( ".." | FieldPattern, { ",", FieldPattern }, [ ",", ".." ] ), [ "," ] ], "}" ;
TuplePattern = "(", [ Pattern, { ",", Pattern }, [ "," ] ], ")" ;
VariantPattern = ( Type, "::" | "." ), Identifier, [ TuplePattern | NamedPattern ] ;
StructPattern = Type, NamedPattern ;
Variant      = Type, "::", Identifier, [ Arguments | Fields ] ;
Reflection   = "type_info", "(", Expression, ")", ".",
               ( "name" | "fields" | "variants" ) ;
Postfix      = Arguments | "?" | ".", Identifier, [ Arguments ] | ".", TupleIndex ;
```

`Path` 的第一段可为模块名。`Variant` 的前缀必须是枚举类型。头部的顶层表达式禁用 Trailing 和 Fields。参见[运算符优先级](#运算符优先级)。范围仅用于迭代。

## 诊断与验证

| 错误码 | 含义 |
| --- | --- |
| E200 / E231 | 重复声明或绑定隐藏了声明 |
| E202 / E229 | 类型不匹配或整数字面量无法精确表示为目标浮点类型 |
| E227 | 循环跳转无目标、标签无效或重复 |
| E228 / E230 | 尾随块与声明不符或无法推导完整类型实参 |
| E222 / E233 | 传播目标或错误类型不匹配，或 try 缺少结果或类型信息 |
| E239 / E240 | 需要闭包参数类型或闭包体引用了未绑定的名字 |
| E237 | 状态结构体或初始化签名不合法 |
| E255 / T019 | defer 目标不合法或任务组登记数超限 |
| E259 | select 分支、候选操作或任务句柄用法不合法 |
| E236 | spawn 所在函数、调用形式或目标返回类型不符合要求 |
| E234 | 禁止挂起的上下文调用了可能挂起的操作或启动任务 |
| E235 | 接口组合、方法、约束或实现断言不成立 |
| E232 | 检测到隐式丢弃，应写 `let _ = ...;` |

```sh
cargo test -p tyle-compiler --test clarity
cargo run -q -p tyle-cli -- check examples/clarity.tyl
cargo run -q -p tyle-cli -- run examples/clarity.tyl
```

## 定宽数值

| 类型 | 范围或格式 |
| --- | --- |
| `i8`、`i16`、`i32`、`i64` | 有符号 N 位，−2ᴺ⁻¹ 到 2ᴺ⁻¹−1 |
| `u8`、`u16`、`u32`、`u64` | 无符号 N 位，0 到 2ᴺ−1 |
| `f32`、`f64` | IEEE 754 binary32、binary64 |

这十种内建类型都有独立的类型身份，可作类型值、参数、返回值、字段和泛型实参。宿主必须提供签名对应的 Value 变体。见[颜色与坐标示例](../examples/widths.tyl)。

### 目标相关整数

`usize` 和 `isize` 是透明别名，按编译目标的指针位宽解析。32 位目标对应 `u32/i32`，64 位目标对应 `u64/i64`。支持 `42usize`、`-1isize`、`usize(n)` 和 `let n: usize = 0;`。泛型与反射使用解析后的类型身份，例如 32 位目标满足 `type_of(1usize) == u32`。转换和算术沿用对应定宽类型的检查规则。默认整数仍为 `i64`，已有容器 API 的签名保持不变。这两个类型不提供地址转换或内存访问。

`tyle_compiler::compile` 默认使用 `Target::HOST`。单文件用 `compile_for_target(bytes, target)` 指定布局，多文件用 `Project::set_target`，切换目标时清空已解析的导入缓存。目标布局指定 usize 和 isize 对应的指针宽度。

### 字面量与类型推导

十进制数可紧接上表中的类型名。小数或带指数的字面量只接受浮点后缀，例如 `1.25f32` 和 `1e-3f64`。直接负号与数值一起检查范围，因此 `-128i8` 合法，`128i8`、`-0u8` 和 `256u8` 均报 E104。对表达式取负仍是独立运算，`-(-128i8)` 触发 Overflow。

后缀固定类型。无后缀整数和小数分别默认 i64 和 f64，直接字面量可从标注、参数、返回值或字段获得目标类型。二元表达式中，同类的已定型操作数可约束另一侧的字面量，例如 `1 + 2u8` 和 `0.5f32 * 2.0`。整数与浮点数混算须显式转换，`1 + 2.0` 不合法。

整数字面量的绝对值最多为 2⁶⁴−1。用于浮点位置时必须能精确表示，`16777217f32` 报 E229。写 `f32(16777217)` 允许舍入。小数和带指数的字面量直接按目标精度解析，结果须有限。

### 运算和显式转换

### 管道调用

`x |> f(a) |> g()` 等价于 `g(f(x, a))`。每一步把左侧结果作为第一个位置参数，左侧只求值一次，随后按源码顺序求值显式实参。类型检查、命名参数和默认值沿用普通调用规则。

```tyle
module math {
    fn add(value: i64, by: i64 = 1) -> i64 {
        value + by
    }

    fn scale(value: i64, by: i64) -> i64 {
        value * by
    }
}

fn main() -> i64 {
    10 + 10
        |> math::add()
        |> math::scale(by: 2)
}
```

上例先计算 `10 + 10`，再用 `add` 的默认增量 1，最后乘以 2，得到 42。完整代码见 [pipeline.tyl](../examples/pipeline.tyl)。

右侧必须写出函数名和圆括号，允许模块限定名和显式类型实参。不支持裸函数名、方法简写、尾随块或用 `_` 指定插入位置。后缀 `?` 作用于当前调用，`x |> parse()? |> normalize()` 等价于 `normalize(parse(x)?)`。传播错误时跳过后续调用及其实参。

### 运算符优先级

从高到低依次为调用与成员访问及 `?`、前缀 `!` `~` `-`、乘除和整数余数 `* / %`、加减、移位 `<< >>`、按位与 `&`、按位异或 `^`、按位或 `|`、数值比较 `< <= > >=`、相等比较 `== !=`、逻辑与 `&&`、逻辑或 `||`、管道 `|>`、范围。二元运算左结合，实参和操作数按源码顺序求值。

- `!`、`&&` 和 `||` 只接受 bool。`false && rhs` 和 `true || rhs` 跳过右侧求值，但仍对其做类型与效果检查。
- `%` 取向零截断后的余数。除数为零触发 DivisionByZero，最小有符号整数对 −1 取余触发 Overflow。
- `~` 和二元位运算只接受整数，二元操作数必须同型。左移丢弃宽度外的位，右移按有符号性补符号位或零。移位数为负或大于等于位宽时触发 Bounds。
- 可变局部变量可写 `+= -= *= /= %= &= |= ^= <<= >>=`，先读取原值再求右侧，成功后写回。复合赋值是语句。例见[权限计算器](../gui/plugin/permissions.tyl)。


- 二元数值运算要求操作数同型。整数按本类型检查加减乘除，除法向零截断。除零触发 DivisionByZero，越界触发 Overflow，包括最小有符号整数除以 −1。无符号类型不支持一元负号。
- 浮点每步按声明精度舍入。浮点除零遵循 IEEE 754。NaN 不等于自身，正负零相等。传参、存取、返回保留位模式，取负翻转符号位，算术或跨精度转换产生的 NaN 使用规范位模式。
- `目标类型(表达式)` 在不同数值类型间转换。整数转整数检查范围。浮点转整数先向零截断再检查范围，非有限或越界触发 Overflow。整数转浮点及 f64 转 f32 允许舍入，后者可产生无穷。要传入超过 i64 上限的整数，可写 `f64(18446744073709551615u64)`。
- 整数可作匹配模式、Map 键和同型范围端点。范围到达包含的终点即停止。`.sum()` 保留元素类型及其溢出规则。容器位置索引和枚举序号为 i64。

验证后的寄存器每槽 8 字节。窄类型不承诺容器紧凑布局或宿主 ABI。尚无 f16、平台宽度 int/uint 或隐式回绕。

## 命名实参

```tyl
fn size(width: i64, height: i64, scale: i64) -> i64 {
    width * height * scale
}
fn main() -> i64 {
    size(7, scale: 2, height: 3)
}
```

`argument = [identifier ":"] expression`。调用列表允许结尾逗号。位置实参必须在所有命名实参之前，每个形参最多提供一次，必填参数不能缺失。名字只在当前调用签名里解析。先按书写顺序求值，再按声明顺序传递寄存器。拒绝 `size(width = 7, ...)`，等号保留给赋值。现有位置调用无需修改。

具名函数、导入、泛型函数、方法、spawn 和尾随块前的普通参数都适用。接口调用采用静态接口声明中的名字。参数改名会影响使用该名字的调用方。尾随块占据最后一个回调位置。闭包类型和内建操作没有公开参数名，按位置调用。见[正反例](../crates/compiler/tests/named_arguments.rs)。

## 默认值与派生比较

```tyl
#[derive(Eq)]
struct Prefs { size: i64 = 16, wrap: bool = true }

enum Rule {
    Binary { name: str, locked: bool = true, deps: Vec<str> = [] },
}

fn binary(name: str, locked: bool = true, deps: Vec<str> = []) -> Rule {
    .Binary { name, locked, deps }
}

fn main() -> bool {
    let cli = binary("app", deps: ["core"]);
    let saved = Prefs {};
    let draft = Prefs { size: 18, ..saved };
    draft != saved
}
```

- 在具名字段或形参的类型后写 `= 默认值`。可以用数值、布尔、文本、字节串、空向量 `[]`、无载荷枚举变体（如 `.None`）和由这些值递归组成的 `.{ ... }`。结构体默认值允许省略有默认值的字段，禁止字段简写和 `..base`，默认值展开最多嵌套 32 层。默认值按声明类型检查，禁止引用调用者变量、其他参数或执行函数。泛型在具体化时检查，省略的参数不提供推断依据。
- 显式实参按源码顺序求值，然后按声明顺序补缺。要跳过中间参数，后续使用命名实参。尾随块始终对应最后一个回调。方法的默认值来自接收者的静态类型，接口和实现可以各自声明。闭包调用和宿主直接调用 VM 仍需传齐参数。
- 具名构造可以省略有默认值的字段。写了 `..base` 时所有省略字段都取自基值。字段默认值不影响模式匹配，JSON 解码默认仍要求必填字段。用 `#[json(default)] size: i64 = 16` 明确复用数字、bool 或 str 字面量默认值。用 `#[json(default = 16)] size: i64` 单独指定 JSON 默认值。同时写两份值报 E242。
- `#[derive(Eq)]` 为结构体和枚举生成同型的 `==` 与 `!=`。枚举先比较标签，再比较当前载荷。字段比较在首个差异处停止，浮点沿用数值比较规则。嵌套自定义类型也要声明 Eq。Option、Result、元组和定长数组可直接比较，和派生字段一样递归检查内部类型。opaque 按宿主身份比较。Vec、Map、Ref、闭包和接口均不支持隐式相等，也不能作为派生比较的字段。跨包比较仍遵守字段可见性。

## 数据校验

校验也可以完全用普通函数编写。[Settings 示例](../examples/validate.tyl) 使用 `#[pure] fn validate(kind: Type<Settings>, data: Settings) -> Result<Settings, str>` 返回业务错误。已有具体参数类型时可省略第一个形参。泛型版本可用 `Type<T>` 关联类型值与数据，访问具体字段需已知布局。

若调用方只需要成功时的类型值，可用下列[已测试写法](../crates/compiler/tests/stdlib.rs)。`Type<T>` 在编译期关联两个实参。`?` 原样传播校验错误。成功时的 `type` 仍是普通类型值，不能作为数据已经校验的凭证。

```tyl
#[pure]
fn validate<T>(kind: Type<T>, data: T) -> Result<type, str> {
    let _ = schema::validate(data)?;
    Result::<type, str>::Ok(kind)
}
```


```tyl
#[pure] fn positive(x: i64) -> bool { 0 < x }
#[pure] fn ordered(x: Interval) -> bool { x.start < x.end }

#[validate(ordered)]
struct Interval {
    #[json(rename = "from", default = 1, validate = positive)]
    start: i64,
    end: i64,
}

fn main() -> bool {
    let input = json::decode(Interval, "{\"end\":3}");
    let form = schema::validate(Interval { start: 3, end: 1 });
    if input.is_err() { return false; }
    form.is_err()
}
```

- VM 的 `schema::validate_all(value)` 返回 `Vec<ValidationIssue>`。每项有 `path: str` 和 `message: str`。路径使用 JSON 字段名、从零开始的下标和 Map 键，例如 `groups["dev"][0].port`。根对象使用 `$`。空列表表示通过。校验错误可以累积，Trap 仍会立即中止执行。
- `json::decode(T, text)` 和 `schema::validate(value)` 返回 `Result<T,str>`。后者直接校验已有值。构造、赋值、编码不会隐式校验，需在数据进入应用的边界调用。
- 具名结构体字段支持 `#[json(...)]`。rename 同时作用于编码和解码，字段缺失时才应用同型数值、bool 或 str 字面量默认值。显式 null 仍须符合字段类型。字段映射不能重名。
- 字段校验函数接收字段值，结构体或枚举的 `#[validate(name)]` 函数接收整个值。编译器要求单参数纯函数。返回 `bool` 时 false 表示失败，返回 `Option<str>` 时 `.None` 表示成功，`.Some(message)` 提供失败原因。按声明顺序检查，先校验嵌套值，再检查字段，最后检查整体。数组、Map 的值、Option 和枚举所选载荷会递归检查。带校验的递归模式或超过 32 层的校验展开会被拒绝。
- 首个 false 返回 Err，消息标识类型及失败字段的 JSON 名或整体类型。暂不收集多条问题或完整数组下标路径。函数内 Trap 仍向宿主传播。校验规则属于编译器生成的代码，直接构造的 IR 不可作为已校验数据的证明。

## 标准库与插值

参见[服务器配置示例](../examples/standard.tyl)和[语义测试](../crates/compiler/tests/stdlib.rs)。

| 类型 | 操作 |
| --- | --- |
| str | is_empty、bytes、chars、intern、trim、trim_start、trim_end、split、replace、to_lowercase、to_uppercase、starts_with、ends_with、contains、find、slice |
| bytes | is_empty、first、last、get、len、find、contains、slice、按整数宽度和字节序读写，例如 read_u32_be、write_i64_le |
| Vec | is_empty、first、last、sort、reverse、insert、remove、slice、contains，字符串数组可 join |
| Map | is_empty、remove、contains_key、values、entry，entry 返回 Option |
| 迭代器 | take、skip、zip、find、any、all、collect。zip 右侧用数组或 bytes，按较短一侧停止。collect 逐项复制不可变数组，长序列可能有二次开销 |
| Option 与 Result | map、and_then、unwrap_or、状态查询，Result 还可 map_err。另见[转换和惰性回退](#option-和-result-辅助方法) |
| math | abs、min、max、clamp、sqrt、sin、cos、floor、ceil、round、trunc、pow |

`first()` 和 `last()` 返回 Option，空输入得到 `.None`。`math::trunc(x)` 向零截断并保留浮点类型。`math::pow(x, y)` 计算浮点幂，两个参数须为同型浮点数。

`s.intern()` 将字符串驻留为 atom，受宿主堆预算限制。`dep::get(T)` 按类型查询宿主提供的数据。`build::action(name, input)` 接受两个 str，登记动作并返回 bool，执行由宿主决定。两种宿主操作分别授权，Trap 会回滚本次登记。驻留和宿主操作均不能用于纯函数或常量初始化。

容器变换返回新值。slice 区间左闭右开，字符串下标按 UTF-8 字节，截断码点会触发 Bounds。字符串和 bytes 的 find 未命中返回 -1。普通字符串可写 `${name}`、`${fps:.2}`、`${color:08x}`、`${value:?}`，对应默认显示、定点小数、补零十六进制和调试显示。也可调用 fmt::display、fmt::debug。格式在编译期检查，输出消耗 fuel 和堆空间。字面量美元符号可写成 `\u0024`。bytes 字面量不插值。

### 标准输出

`print(text)` 和 `println(text)` 写入标准输出，`eprint(text)` 和 `eprintln(text)` 写入标准错误。四者都接收一个位置参数 `str` 并返回 `void`。带 `ln` 的函数追加一个 LF。使用字符串插值格式化其他类型，例如 `println("count = ${count}")`。输出空行写作 `println("")`。

这些函数按普通内建函数解析，同名局部绑定或具名函数优先。输出有副作用，禁止在 `#[pure]` 和常量求值中使用。编译器将它们降低为 `io::print`、`io::println`、`io::eprint` 和 `io::eprintln` 四个同步宿主导入。嵌入式 VM 默认拒绝，宿主可以[按流授权](BINDINGS.md#标准输出)。写入前按字符串字节长度计费，已写出的内容不会随 Trap 回滚。

### 调试表达式

`dbg(expr)` 将调用位置、表达式源码和调试值写入标准错误，返回表达式原值。表达式只求值一次，可以在计算中插入，也可以单独写成一条语句。写入失败或表达式触发 Trap 时立即退出。

```tyl
fn main() -> i64 {
    let n = 20;
    let twice = dbg(n * 2);
    dbg(twice, "done");
    twice + 2
}
```

运行 `tyle run demo.tyl` 时，标准输出为 `42`，标准错误为

```text
[demo.tyl:3:17] n * 2 = 40
[demo.tyl:4:5] twice, "done" = (40, "done")
```

- `dbg()` 只输出当前位置，返回 `void`。多个实参从左到右各求值一次，返回元组。
- `dbg` 是编译器内建名称，使用普通调用语法。它需要 `io::eprintln` 权限，不能用于 `#[pure]` 或常量求值。发布构建也保留输出，源码片段和文件名会进入编译产物，避免打印密钥等敏感数据。
- VM 的 `dbg`、`fmt::debug` 和 `${value:?}` 支持结构体、枚举、元组、数组、Vec 和 Map。字节串以十六进制显示。引用、闭包、Channel 和 opaque 句柄只显示类型，不展开内部状态。嵌套达到 24 层时显示 `...`。实验性 C AOT 的调试格式仅支持基础类型。

## 分支表达式和解构

[完整示例](../examples/branches.tyl) 返回 42。

```tyl
fn bounds(a: i64, b: i64) -> (i64, i64) {
    if a < b { (a, b) } else { (b, a) }
}

fn width(input: Option<(i64, i64)>) -> i64 {
    let Some(pair) = input else { return 0; };
    let (lo, hi) = bounds(pair.0, pair.1);
    hi - lo
}
```

- if 作表达式时必须有 else，支持 else if。条件为 bool，只执行选中的分支。每个能继续执行的分支以同型表达式结尾，末尾不写分号。提前 return、break 或 continue 的路径不产生合流值。没有任何结果路径的表达式会被拒绝。普通条件语句仍可省略 else。
- 元组是固定布局的值，支持 2 至 16 个元素，位置从 0 开始。用 `(T, U)` 写类型，`(a, b)` 构造，按书写顺序求值。多返回值就是返回一个元组。嵌套元组可按位置读取、解构，JSON 表示为固定长度数组。`(x)` 仍然只是括号，暂不支持单元素元组。注册表中元组的规范名为 `Tuple<T,U>`。
- `let Point { x, y: other } = p;` 按字段名解构。用 `..` 忽略剩余字段。解构绑定不可变，初始化表达式只求值一次。可能匹配失败的模式必须带 `else { ... };`，失败块必须退出当前路径，不可引用成功绑定。不可失败的模式不允许 else。
- 枚举模式可用限定名或 `.Variant`，let 模式最外层的 Some、Ok、Err 还允许省略前导点。检查沿用 match 的模式矩阵。见[分支测试](../crates/compiler/tests/if_expr.rs)和[解构测试](../crates/compiler/tests/destructure.rs)。
