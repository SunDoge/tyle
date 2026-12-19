# 用 Tyle 编写 Plico 编辑器设置面板

![Plico 实际窗口截图](settings.png)

在 Tyle 仓库根目录运行。把第一个参数换成本地 Plico 源码目录。构建脚本在临时 Cargo 工作区运行测试并编译桌面程序。运行窗口需要图形会话。

```sh
D=experiments/plico
export PLICO_TARGET_DIR="$PWD/target/plico-settings"
app=$(bash "$D/build_settings.sh" "$HOME/code/projects/plico")
"$app" "$D/editor_settings.tyl" /tmp/tyle-editor-settings.json
```

点击 Larger，切换行号和自动换行，查看预览。Revert 恢复上次保存的值。Restore defaults 将脚本默认值放入草稿。只有 Save changes 会写入文件。再次启动时会读取已保存的字号、行号和换行偏好。修改脚本后重新启动即可，无需重编 Rust。

## 写一个组件

[面板脚本](editor_settings.tyl)把设置分成外观、阅读选项和预览三个子组件。例如下面的组件可以通过在 settings 的 column 中调用 size_control(s) 来复用。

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

- 所有子组件接收同一个类型的状态，直接传入当前参数。row、column 和 card 可嵌套，间距为 0 到 128 的整数字面量。
- text、hint、heading、title 接受字符串表达式。toggle 的第二个参数是布尔表达式。code 绑定内容、字号、换行和行号，最多预览 64 行。
- button、toggle、submit 的标题为字符串字面量。尾随闭包用一个表达式返回新状态。多步处理写成普通 Tyle 函数，例如 resize。
- [宿主](settings.rs)声明 Editor 和 Prefs，校验字号范围及保存权限。保存使用同目录临时文件和原子替换。脚本不能选择路径。已有 JSON 无效时报告错误并保留文件。

## 嵌入和限制

[Panel<S>](panel.rs) 通过 Panel::compile 接收源码、入口名和初始化函数。S 需要支持 Tyle 双向转换和 Clone。Host 自动收集嵌套类型，面板复用一块工作区，每次刷新在同一个 Session 中求值所有绑定。Panel::show 将 Change 或 Submit 以及新旧快照交给宿主。回调、绑定或宿主提交失败时保留旧快照和视图。宿主可通过 state 读取快照，通过 set_state 替换快照并请求 Plico 重建。宿主自行负责外部副作用的原子性。

编译器先检查组件，展开静态布局，再把绑定与回调表达式生成的函数交回 Tyle 检查和验证。布局最多展开 512 个节点，嵌套深度上限 24，禁止递归。每个绑定或回调有 20,000 fuel。更新会重算面板的所有绑定，普通重绘复用结果。当前没有按字段跟踪依赖、动态子列表或文本输入。列表基准和面板分别注册各自的提取器，不能混用。该实验尚未为不可信插件提供进程隔离或总资源限额。

构建脚本中的六项测试用 Plico TreeTester 和临时文件覆盖控件交互、保存重开、无效文件、写入失败重试、子组件复用、外部状态更新、陷阱回滚及非法布局。截图来自 Weston 虚拟显示器上的 Plico 桌面窗口。
