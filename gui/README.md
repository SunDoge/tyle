# Tyle + Plico

使用 Plico v0.10.0 的 TreeView 和原生桌面宿主。独立工作区使图形依赖仅参与示例构建。

```sh
cargo run --locked --manifest-path gui/Cargo.toml
cargo test --locked --manifest-path gui/Cargo.toml
```

![Plico 原生窗口点击 Raise 后显示 50%](preview.png)

[settings.tyl](plugin/settings.tyl) 接收 JSON，产生面板标题、读数和带闭包的按钮列表。点击由 Plico 分发，Tyle 校验音量范围并返回下一份 JSON。Rust 持有当前配置及闭包根，成功构造新面板后释放旧回调。配置仅在内存保存。修改脚本后点击 Reload script，编译或安装失败保留原面板。示例从构建时的源码目录读取脚本。

[测试](src/main.rs) 使用 Plico TreeTester 驱动点击，覆盖垃圾回收、失败回退、除零恢复和保留配置的热重载。原生窗口在 Linux Xvfb 中用鼠标点击 Raise 后从 45% 变为 50%。该示例尚未进行数小时稳定性验证。

## Unix 权限计算器

```sh
cargo run --locked --manifest-path gui/Cargo.toml -- --permissions
```

![权限计算器显示 644 和 rw-r--r--](permissions.png)

点击 Owner、Group、Others 三行的 Read、Write、Execute 按钮，即时查看八进制和符号表示。预设提供 600、644、755。工具计算九个基本权限位，不读取或修改文件权限。

[脚本](plugin/permissions.tyl)计算每个按钮对应的位掩码，并在闭包中保存下一次点击的结果。Rust 宿主负责显示和重载。点击 Reload script 保留当前值。测试用格雷码依次切换单个位，遍历全部 512 种组合，与 Rust 生成的八进制和符号表示逐一核对。
