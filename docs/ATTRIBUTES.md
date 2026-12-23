# 接口属性设计草案

结构体和枚举支持 [`#[derive(Eq)]`](LANGUAGE.md#默认值与派生比较)。当前已支持 [`#[test]`、`#[case(...)]`、`#[case::name(...)]`、`#[ignore]`](TOOLING.md#test)、函数属性 [`#[sendable]`](LANGUAGE.md#sendable)、`#[pure]`、`#[trailing]`、`#[no_suspend]`、临时回调参数属性 `#[noescape]`、导入属性 `#[suspend]` 以及结构体和枚举上的 [`#[implements(Draw)]`](LANGUAGE.md#结构化接口)。可选的 [`#[state]`](LANGUAGE.md#可选状态) 用于宿主热重载。数据校验支持 [#[json(...)] 和 #[validate(name)]](LANGUAGE.md#数据校验)。以下着色器属性仍为设计草案。

## 宿主注册函数属性

Rust 宿主可以通过 [tyle::extension](../crates/compiler/src/extension.rs) 为单文件编译器注册扩展。扩展名是单个 ASCII 标识符，只能用在顶层具体函数上，不能叠加、带参数或覆盖内建属性。注册表归当前 Compiler 实例所有。普通 compile、项目加载、CLI 和 LSP 没有默认注册插件，遇到未知属性仍报 E105。

```rust
use tyle::{Diagnostic, Type, extension::{Compiler, Extension, FunctionView}};

struct Config;
impl Extension for Config {
    const ATTRIBUTE: &'static str = "config";
    type Artifact = String;

    fn extract(&self, f: FunctionView<'_>) -> Result<String, Diagnostic> {
        if !f.params.is_empty() || f.result.ty != Type::Bool {
            return Err(Diagnostic {
                code: "CFG01",
                message: "expected fn() -> bool".into(),
                span: f.span,
            });
        }
        Ok(f.name.to_owned())
    }
}

fn main() -> Result<(), Diagnostic> {
    let mut compiler = Compiler::default();
    compiler.register(Config)?;
    let (module, artifacts) = compiler.compile("#[config] pub fn enabled() -> bool { true }")?;
    let name = artifacts.get::<Config>("enabled").unwrap();
    assert!(module.function(name).is_some());
    Ok(())
}
```

宿主在整份源码通过类型检查和字节码验证后才收到回调。FunctionView 提供函数签名、源码区间、只读函数体和验证后的模块。Expr::ty() 提供表达式在降低时推导的类型，模式、范围等没有独立寄存器的语法节点可能返回 None。当前接口暴露编译器的已检查语法树，尚无稳定 HIR 兼容承诺。编译产物由函数名和扩展的 Rust 类型共同标识，扩展可以返回带位置的诊断。扩展无法通过该接口改写代码或更改语法。

只注册可信 Rust 代码。扩展与宿主有相同的进程权限，回调的执行不受脚本 fuel 限制。脚本不能指定要加载的原生库。应用可在新配置编译、提取和业务校验都通过后再替换旧配置。参见 [Plico 组件扩展](experiments/plico/COMPONENT.md) 和[扩展回归测试](../crates/compiler/tests/compiler_extensions.rs)。

## 让接口约束与声明放在一起

以着色器入口为例，宿主提供一个接口描述，编译器检查参数与返回值怎样对应接口槽位。下面用标量表示数据，避免预设向量类型或图形后端。

```rust
#[shader.interface]
struct Vertex {
    #[shader.location(0)]
    x: f64,
    #[shader.location(1)]
    y: f64,
}

#[shader.vertex]
fn transform(
    vertex: Vertex,
    #[shader.builtin(vertex_index)] index: i64
) -> #[shader.location(0)] f64 {
    return vertex.x + vertex.y;
}
```

- 函数属性选择入口角色。结构体属性标记一组可复用的接口字段。
- 字段、参数、返回位置分别描述对应值在边界上的映射。输入与输出方向由声明位置推导。类型仍由 Tyle 的签名决定。
- 检查入口时展开结构体字段，在同一方向内检查重复位置、类型及内建值的可用性。输入和输出可以各自使用位置 0。诊断应同时指出冲突的两处声明。
- 入口的绑定表供宿主链接时校验。普通函数复用同一结构体时，字段保持原来的值语义。属性本身不授予读取设备或调用宿主的权限。

## 内建与用户扩展

编译器拥有影响语言语义的属性，负责验证纯度、调用方式等约束。将来可让宿主显式注册带命名空间的属性，声明允许的位置、参数类型、重复规则和检查阶段。用户扩展先支持读取静态元数据和生成接口描述。若再引入代码生成，生成结果也必须通过名称解析、类型检查和 IR 验证。扩展不能覆盖内建属性或自行授予权限。
