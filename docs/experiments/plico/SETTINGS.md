# 用 Tyle 编写 Plico 编辑器设置面板

![Plico 实际窗口截图](../../../experiments/plico/settings.png)

在 Tyle 仓库根目录运行。把第二个参数换成本地 Plico 源码目录。构建脚本在临时 Cargo 工作区运行测试并编译桌面程序。运行窗口需要图形会话。

```sh
D=experiments/plico
export PLICO_TARGET_DIR="$PWD/target/plico-settings"
app=$(bash "$D/build.sh" settings "$HOME/code/projects/plico")
"$app" "$D/editor_settings.tyl" /tmp/tyle-editor-settings.json
```

点击 Larger，切换行号和自动换行，查看预览。Revert 恢复上次保存的值。Restore defaults 将脚本默认值放入草稿。只有 Save changes 会写入文件。再次启动时会读取已保存的字号、行号和换行偏好。修改脚本后重新启动即可，无需重编 Rust。

## 写一个组件

[面板脚本](../../../experiments/plico/editor_settings.tyl)把设置分成外观、阅读选项和预览三个子组件。例如下面的组件可以通过在 settings 的 column 中调用 size_control(s) 来复用。

```tyle
#[component]
fn size_control(s: Editor) {
    row(12) {
        button("Smaller") { resize(s, -1) };
        text("${s.draft.size} px");
        button("Larger") { resize(s, 1) };
    };
}
```

- 子组件可以无参数，也可以接收同一类型的宿主状态，直接传入当前参数。row、column 和 card 可嵌套，间距为 0 到 128 的整数字面量。
- text、hint、heading、title 接受字符串表达式。toggle 的第二个参数是布尔表达式。code 绑定内容、字号、换行和行号，最多预览 64 行。
- button、toggle、submit 的标题为字符串字面量。尾随闭包用一个表达式返回新状态。多步处理写成普通 Tyle 函数，例如 resize。
- [宿主](../../../experiments/plico/settings.rs)声明 Editor 和 Prefs，校验字号范围及保存权限。保存使用同目录临时文件和原子替换。脚本不能选择路径。已有 JSON 无效时报告错误并保留文件。

## 局部状态与生命周期

```tyl
#[component]
fn counter() {
    let clicks = state(0);
    let doubled = computed([clicks] || clicks.get() * 2);

    column(8) {
        text("Double: ${doubled.get()}");
        action("Count") {
            clicks.update([] |n| n + 1);
        };
    };
}
```

在布局中写两次 `counter();` 会创建两个独立实例。实例身份由静态组件树中的调用位置决定。无宿主模型时可以直接构建 `Panel<()>`，初始化函数用 `|_| Ok(())`。需要读写宿主模型时让组件接收一个参数，例如 `fn editor(s: Editor)`。

- 在组件开头用 `let` 声明局部 Signal。整数用 `state(0)`，其他类型用 `state_bool(false)`、`state_str("")`、`state_f64(0.0)`。这些是 [Signal 库](../../SIGNALS.md)的包装函数。可用 `computed` 及其同名类型后缀版本声明派生值。初始化只执行一次，捕获宿主参数得到的是挂载时的快照。动态宿主字段请直接写在控件绑定里。
- 在状态声明和布局之间，可以各写一次 `on_mount() { ... };` 和 `on_unmount() { ... };`。挂载钩子在首次绑定求值前执行。先挂载父组件，再按源码顺序挂载子组件。卸载按相反顺序执行，先取消该实例的 UI 订阅，再调用清理钩子。挂载失败会清理此前成功挂载的实例。
- `action("Count") { ... };` 允许多条语句，自动沿用宿主快照。一个事件内的局部写入与宿主更新合并刷新。相同值不会通知 Signal 观察者。普通按钮、开关和提交按钮仍返回新快照。
- 面板存活期间，普通重绘和宿主 `set_state` 都保留局部状态。`panel.unmount()` 消费面板并报告清理错误。直接丢弃时也执行清理，错误无法返回。重新创建面板会重新初始化局部状态。

## 嵌入和限制

[Panel<S>](../../../experiments/plico/panel.rs) 通过 `Panel::compile` 接收源码、入口名和初始化函数。S 需要支持 Tyle 双向转换、Clone 和 PartialEq。`Panel::compile_with` 额外接收创建 Host 的函数，可显式授权钩子使用的宿主操作。两次编译必须提供相同的绑定。宿主应保证初始化或清理中执行的外部操作能处理失败。

[提取器](../../../experiments/plico/panel_compile.rs)按照已检查的静态布局生成挂载函数，交给 Tyle 再次检查和验证。每个实例在同一个面板的运行时内保留独立的事件闭包。Signal 按运行时的实际读取关系追踪依赖。宿主的直接标量字段读取（包括嵌套路径）按路径比较，传递整个快照和复杂控制流保守地依赖整个模型。宿主快照改变时仍需检查相关组件的字段。Plico 在重建时仍遍历控件树，绘制复用缓存的属性值。

`Panel::show` 把 Change 或 Submit 以及新旧快照交给宿主。事件、绑定或宿主提交失败时保留旧快照和属性，同时回滚 Signal 写入与依赖关系。外部副作用由宿主保证原子性。`last_updates()` 统计最近一次成功更新写入的属性数，失败清零。宿主通过 `set_state` 替换快照后自行请求重建。

当前支持静态嵌套，尚未处理动态列表的插入、删除和重排。布局最多展开 512 个节点，嵌套深度上限 24，禁止递归。每个面板限制 4096 个响应式节点，每次进入脚本最多 500,000 fuel。编译器的函数、寄存器等限额仍然适用。该实验没有为不可信插件提供进程隔离或总资源限额。

构建脚本中的测试覆盖控件交互、保存重开、外部快照更新、实例隔离、依赖切换、生命周期、回滚和非法布局。重复布局测试挂载 100 个计数器，连续更新同一实例 500 次，断言每次只有一个绑定写入，并检查其余 99 个计数器保持初值。此测试不测量窗口 FPS。截图来自 Weston 虚拟显示器上的 Plico 桌面窗口。
