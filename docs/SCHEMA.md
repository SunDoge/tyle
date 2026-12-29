# 编译期 Schema 可行性与边界

[运行示例](../examples/schema.tyl) 在编译期用两个普通纯函数构造名义结构体。构造器通过编译器提供的 with_field 添加字段。User 出现在静态标注中，访问不存在的字段会编译失败。

```tyl
struct Empty {}

#[pure]
fn named_record(base: type) -> type {
    with_field(base, "name", str)
}

#[pure]
fn user_schema() -> type {
    let named = named_record(Empty);
    let aged = with_field(named, "age", i64);
    with_field(aged, "bio", Option::<str>)
}

type User = user_schema();
```

运行 `cargo run -q -p tyle-cli -- test examples/schema.tyl`。输入经过 JSON 解码，再由手写的纯函数验证年龄和姓名长度。姓名按 Unicode 标量计数，最多读 33 个就能判断是否超过 32。缺少 bio 时得到 None。测试包含错误输入和中文姓名。[编译器测试](../crates/compiler/)tests/stdlib.rs) 还检查生成的字段类型和最终模块中没有 named_record、user_schema、with_field。

## 当前成本

[编译器](../crates/compiler/)src/parse/stage.rs) 在独立注册表内生成并验证程序，复用寄存器 VM。每次类型求值有 4096 fuel、16 帧、1024 槽、64 个堆对象和 65536 字节堆预算。编译期只开放受控的类型操作。运行时不保留这个构造过程的临时形状表。应用仍需承担结构体布局、解析和校验的开销。当前 [JSON 解码器](../crates/vm/)src/heap/json.rs) 会查询类型描述符。

## 进一步设计，尚未实现

建议先让同一份字段声明产生静态类型和验证函数。继续用 `#[pure]` 标记可复用逻辑，用 `type User = ...;` 要求编译期得到确定类型。运行时 `type` 数据不能更改寄存器布局。

1. 给编译期提供结构化的字段和变体描述，包含字段名、静态类型、默认值及纯校验函数引用。异构字段需要依赖每个字段类型检查校验函数签名。首版可用逐字段构造，避免引入 any。重复字段、错误类型默认值、无限递归布局在编译期拒绝。
2. 将只读描述与生成新名义类型的权限分开。受限构造器产生普通 struct 或封闭 enum，复用现有类型检查、布局和 match 穷尽性检查。omit、extend、partial 可以是库函数。需明确是否允许缺省、是否允许显式 null，以及默认值在什么阶段生效。
3. 编译期遍历有限字段，对每个字段特化访问和验证操作，生成普通的带类型 IR 并再次验证。生成代码保留原声明位置。限制生成指令数和特化次数。运行时输入仍要支付字符串处理和每项校验的 fuel。
4. 静态 JSON 解码需要单独生成按键分派和字段读写代码。用等价输入与现有解码器对比重复键、未知字段、默认值、缺失、null、溢出和错误路径。只有新路径确实不再查询字段描述后，才可宣称该路径零运行时反射。保留通用解码器以测量按类型特化带来的代码体积增长。

验证成功时优先返回 `Result<User, ValidationError>`。仅返回 type 无法证明某个值已经通过验证。如果下游 API 必须区分未验证输入与已验证值，还需要受控构造的独立类型，并检查反射、解码等其他构造入口。SQL、OpenAPI、TypeScript 等导出适合作为独立工具消费同一份描述，由宿主负责写文件。
