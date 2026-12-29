# Tyle 语言导览

[文档目录](README.md) · [项目首页](README.zh-CN.md)

从[快速上手示例](../examples/quickstart.tyl)开始，了解函数、数据类型和控制流。完整语法与边界条件见[语言约定](LANGUAGE.md)。

## 基础语义

目录项目使用 [tyle.toml 和 Git 子包](MODULES.md)。运行 `cargo run -q -p tyle-cli -- run examples/project` 验证跨文件调用。单文件仍支持内联命名空间。

- **函数与绑定**　[类型值](../examples/types.tyl) 与 [循环](../examples/sum.tyl)。函数支持前向引用和互递归。`let` 和参数不可重新赋值，`let mut` 允许同型赋值。内层块可遮蔽外层局部绑定，禁止隐藏类型、函数和模块。非 void 函数不能沿可达路径落出函数体。type_of 先执行一次实参。默认整数为受检 i64，除法向零截断。运行时 type 值不能用于静态标注。
- **[数值](../examples/numbers.tyl)**　支持 [i8/i16/i32/i64、u8/u16/u32/u64、usize/isize、f32/f64](LANGUAGE.md#定宽数值)。整数按声明宽度检查溢出，浮点按声明精度逐步舍入。`i64` 独立保存全部 64 位，范围为 −2⁶³ 到 2⁶³−1。`f64` 使用 IEEE 754 双精度，支持 `1.5`、`2e-3`、负号、四则运算和比较。浮点字面量必须有限。浮点除零按 IEEE 754 产生无穷或 NaN。混合运算须显式转换，`f64(i)` 对不能精确表示的整数舍入，`i64(x)` 向零截断，对非有限值或越界值触发 Overflow。无 NaN 装箱。
- **模式匹配**　[枚举与 match](../examples/build.tyl)。支持单元、位置和具名载荷。具名参数按源码顺序求值、按声明顺序存储。已知目标枚举时可直接构造 `.Ok(user)`，见 [JSON 校验示例](../examples/validation.tyl)。模式可写 `.Ok(.Some(n))` 或 `.Done { code, .. }`，支持完整路径、通配符 `_`、整数和布尔字面量。见[模式简写](LANGUAGE.md#match-模式简写)。守卫不参与穷尽证明。E212 表示被遮蔽的模式，E213 附遗漏样例，E214 表示模式矩阵超出预算。禁止递归内联布局和枚举隐式相等。
- **数据类型**　不可变 UTF-8 文本 str 与二进制 bytes。`text.bytes()` 提供零拷贝视图，`str.from_utf8(data)` 检查编码，`text.chars()` 按 Unicode 标量遍历。见[示例](../examples/utf8.tyl)和 [Rust 互操作](RUNTIME.md#rust-字符串互操作)。`struct` 按名义区分，`type A = B;` 声明透明别名。用 `module geometry { struct Point { x:i64 } }` 定义同一源码内的命名空间，通过 `geometry::Point` 引用。通过 `type_info(t).name`、`type_info(t).fields`、`type_info(t).variants`、`type_info(t).methods` 读取反射信息，后三者返回 JSON 描述字符串。宿主可直接读取 Registry 的结构化描述。opaque 声明的对象只能由宿主提供。用 [`opaque` 和 `HostPtr`](RUNTIME.md#rust-对象与动态分发) 可从脚本调用 Rust trait 对象。
- **精确类型**　类型字面量、不可变别名和 type_of 可保留精确类型，`Type<User>` 限定特定类型值，允许拓宽为 type。在 `if t == User { ... }` 内可收窄不可变的动态类型。见[解码示例](../examples/json.tyl)和[测试](../crates/compiler/tests/runtime.rs)。[JSON 解码](LANGUAGE.md#json-解码) 支持数值、布尔、字符串、嵌套结构体、数组、Option、字符串键 Map 和枚举。null 或缺失字段仅对 Option 合法。解码错误以 str 返回。
- **[数组](../examples/arrays.tyl)**　动态集合写作 `Vec<T>`，定长值写作 `Array<T, N>`，两者都支持 `xs[i]`。`[1, 2]` 默认推导为 `Vec<i64>`，`[0; 2]` 默认为定长数组。写入副本不会改变原值，需要共享写入时用 `&xs`。见[长度与初始化规则](LANGUAGE.md#容器操作)。
- **泛型**　[泛型与容器](../examples/containers.tyl)。按需单态化函数、枚举和结构体。可以显式写出 `identity::<i64>(42)`，也可以让编译器从调用位置推导。Option 和 Result 使用普通泛型枚举定义。[try 块](../examples/try.tyl) 用末尾表达式构造 Ok，`?` 把 Err 传播到最近的 try 或兼容的返回边界。Option 返回函数也支持传播 None。Trap 始终终止调用。[容器方法](LANGUAGE.md#容器操作) `xs.push(v)` 和 `m.put(k, v)` 返回新容器，`m.get(k)` 返回 Option，`m[k]` 在缺键时触发 Bounds，`m.keys()` 按首次插入顺序返回键。`s.len()` 对字符串计 UTF-8 字节。`s.intern()` 将 str 规范化为受限 atom。浮点数可作容器元素和 Map 的值，暂不支持浮点键。
- **编译期计算**　[编译期求值与类型派生](../examples/pure.tyl) 在独立的验证后 VM 中执行。后端选择、两套执行器的测量与限制见[测量记录](MEASUREMENTS.md)。

## 闭包与资源清理

[显式捕获闭包](LANGUAGE.md#显式捕获闭包)可按值捕获并在函数返回后调用。类型统一写作 `fn(i64) -> i64`、`fn()` 等。`[id] || save(id)` 保存创建时的 id，`[] || 42` 无需分配环境。见[示例](../examples/closures.tyl)与 [Rust GUI 回调](BINDINGS.md#保存带捕获的回调)。

[defer 资源清理](LANGUAGE.md#defer-资源清理)支持在离开词法块、任务取消或触发 Trap 时逆序调用预先授权的同步宿主清理函数。

## 共享状态

[`&mut T` 示例](../examples/refs.tyl)演示如何在闭包和调用方之间共享可变状态。使用 `let p = Ref(Point { x: 1 });` 后可以直接写 `p.x += 1;`。字段和方法会自动解引用，详见[共享引用](LANGUAGE.md#按值传参和共享引用preview)。对 `let mut count = 0;` 取址得到可写引用 `let n = &mut count;`，用 `n.* += 1;` 更新。`&count` 始终产生只读引用，即使 count 是可变绑定。复制 Ref 会共享同一份状态，`set` 接受同型值并返回 `void`。创建、读取和写入都不能用于 `#[pure]` 函数。普通 VM 中已经执行的写入在 Trap 后仍然生效。

`&mut Vec<T>` 支持 `push(x)`，成功追加后返回 `true`。`&mut Vec<i64>` 还支持 `insert_unique(x)` 和 `remove_value(x)`，返回是否发生修改。前者仅在值不存在时追加，后者移除首次匹配并保留其余顺序。连续去重插入时，有序列表使用尾部比较或二分查找，较大的乱序列表可在扩容时建立哈希索引。索引也计入 VM 堆额度，碰撞链按访问次数扣 fuel。稳定删除仍需线性移动。普通数组仍按值使用，`get()` 取到的快照不会随后续写入变化。连续编辑可复用容量，取快照和事务内首次写入可能复制整个数组。

[可选 Signal 库](SIGNALS.md)支持按读取追踪依赖、惰性计算、订阅和批量更新。运行 `cargo run -p tyle --features signals --example signals`。

## 结构化接口

```tyle
interface Draw {
    fn draw(scale: i64) -> i64;
}

#[implements(Draw)]
struct Button { width: i64 }

impl Button {
    fn draw(self, scale: i64) -> i64 { return self.width * scale; }
}

fn render(widget: Draw) -> i64 { return widget.draw(2); }
fn main() -> i64 { return render(Button { width: 21 }); }
```

方法签名匹配时自动满足接口。去掉 `#[implements(Draw)]` 仍可运行，保留它可在声明处检查实现。运行 `cargo run -q -p tyle-cli -- run examples/interface.tyl` 看[完整示例](../examples/interface.tyl)如何组合接口、约束泛型和遍历不同实现的值，输出 42。详见[接口规则](LANGUAGE.md#结构化接口)。

## 声明属性

`#[pure]` 用于具名函数定义，`#[trailing]` 还可用于同步导入。两个名称在属性之外可以作为普通标识符。关键字 `type` 保持不变。属性在模块限定、泛型实例化与类型求值前解析，纯度和回调签名仍由编译器检查。

`#[no_suspend]` 检查函数或方法不会挂起，`#[suspend]` 用于可挂起的宿主导入。函数属性目前不接受参数。结构体和枚举另可用 `#[implements(Draw)]` 断言接口。`#[test]` 声明零参数布尔测试。每个函数最多使用一个函数属性。未知属性、格式错误、重复、冲突和位置错误分别报告 E105 到 E109。后续面向接口的声明属性见[设计草案](ATTRIBUTES.md)。

## 双向类型检查与局部推导

具名函数的参数、非 void 返回类型和结构体字段必须标注类型。省略返回类型等价于 `-> void`。函数体末尾无分号的表达式直接返回，例如 `fn add(a: i64, b: i64) -> i64 { a + b }`。详见[函数返回值](LANGUAGE.md#函数返回值)。无标注的局部变量从初始化表达式推导，后续赋值不能改变类型。已知的预期类型会传到初始化、赋值、实参、返回值、结构体字段、容器元素、match 分支及部分迭代器回调。见[完整示例](../examples/inference.tyl)。

```tyle
#[pure]
fn choose<T>(sample: T) -> type { return T; }
type Width = choose(1.0);

fn identity<T>(x: T) -> T { return x; }
fn empty<T>() -> Vec<T> { return Vec::<T>(); }

fn main() -> Width {
    let widths: Vec<Width> = empty();
    let items = widths.push(16).push(24);
    let extra: Width = identity(2);
    return items.iter().map(identity).sum() + extra;
}
```

- 整数字面量默认是 i64。在要求 f32 或 f64 的位置可直接写能精确表示的整数，包括负值。无法精确表示时报告 E229，可用 `f32(...)` 或 `f64(...)` 显式舍入。变量不会隐式转型，二元运算保持同型要求，`1.0 + 1` 仍报错。
- 类型位置写 `Vec<T>`，表达式或模式中显式传入类型参数写 `Vec::<T>()`、`Option::<T>::Some(x)` 或 `identity::<T>(x)`。嵌套时写 `Vec::<Vec<i64>>()`。
- 泛型函数从预期结果和全部直接实参收集约束，再确定整数字面量的表示，支持嵌套容器、多个类型参数、精确的 `Type<T>` 和迭代器中的具名回调。调用位置无法确定所有类型参数时报告 E230。实参仍从左到右执行，推导不会回看后续语句。
- `match` 的分支结果必须同型。所有分支都返回相同的精确类型值时保留该精度，返回不同类型值时只能推导出 `type`。编译期类型表达式和运行时函数使用同一套检查规则。

## 迭代器与尾随 lambda

[自定义迭代器](../examples/iterator.tyl) 可以作为 `Iterator<i64>` 参数传递，也可以使用泛型约束 `I: Iterator<i64>`。直接调用 `counter.next()` 更新可变绑定，`for` 遍历游标副本。运行 `cargo run -q -p tyle-cli -- run examples/iterator.tyl` 输出 12。

```tyle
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

这个程序返回 36。范围端点从左到右各计算一次。`..` 不含终点，`..=` 包含终点，降序使用 `(1..=3).rev()`。范围端点须为同一种整数类型。循环变量不可变，`_` 忽略绑定，无标签的 `break` 和 `continue` 作用于最内层循环。`loop`、`while` 和 `for` 都支持[循环标签](LANGUAGE.md#循环与标签)，例如 `'outer: loop { ... }` 内可用 `continue 'outer;` 或 `break 'outer;`。`loop` 可以返回值，例如 `let x = loop { break 42; };`。见[从嵌套循环返回 Option](../examples/search.tyl)。不支持三段式 for。

- 数组和 bytes 直接遍历或调用 `.iter()`。bytes 每项为 u8，长度与下标为 i64。Map 用 `for (key, value) in m`，保持首次插入顺序。循环内给原容器变量重新赋值不会改变本轮遍历的来源。
- 单值流支持 `.map`、`.filter` 和末尾的 `.enumerate()`。反转放在这些适配器之前。可用 `for (i, x) in xs.iter().enumerate()` 取得从 0 开始的序号。数值流可用 `.sum()`，空流返回对应类型的零。`.fold(seed, reducer)` 的回调结果须与初值同型。
- 迭代链使用 `.map(|x| x*x)` 或 `.map(square)`，也可以把表达式 lambda 传给 filter 和 fold。lambda 可以读取外层绑定。适配器链在消费处展开。见[迭代示例](../examples/iterators.tyl)。

## 显式开启 GUI 尾随块

```tyle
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

带参数的尾随块把参数放在大括号之前。参数数量和类型由最后一个回调签名确定。参数不可赋值，可使用 `|x, y|` 绑定多个参数或用 `_` 忽略参数。零参数块省略竖线。见[窗口示例](../examples/window.tyl)。

```tyle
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

块内可写语句，以最后一个表达式或显式 return 给出结果。块内的 return 仅结束当前块。普通实参先求值一次。块仅在执行 `body(...)` 时求值，每调用一次都重新执行，可以读写调用处的局部变量。隐藏的面板可以完全跳过子控件。最后一个参数带有 `#[noescape]` 时，临时块在编译期展开，禁止逃逸、保存和跨块跳转，这种模板不能作为宿主入口或导入。见[嵌套示例](../examples/gui.tyl)，它演示布局计算与条件执行，绘制仍由宿主负责。[响应式布局](../crates/wasm/examples/common/layout.tyl) 演示宿主传入窗口宽度后，如何在单列与双列之间切换。

## `#[pure]` 与 type

```tyle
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

`const` 要求初始化表达式在编译期求值成功。可在模块或函数体内声明，类型标注可省略。普通 `let` 可以依赖运行时输入。完整示例见 [constants.tyl](../examples/constants.tyl)。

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
