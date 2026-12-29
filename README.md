# Tyle

**English** · [简体中文](docs/README.zh-CN.md)

Tyle is a statically typed scripting language written in Rust. Embed it in an application to let users configure behavior, write rules, or build UI components. The host controls which functions scripts can call, how much memory the VM can use, and how many instructions it can execute.

The compiler type-checks `.tyl` source files. An independent verifier checks the generated instructions before the register-based VM runs them.

[Playground](https://tyle.naiwa.dev/playground/) · [Documentation](docs/README.md) · [Core 1.0 compatibility](docs/stability.md) · [Release notes](docs/RELEASE.md)

## Quick start

Install the CLI from a Git tag with Rust 1.100 or later.

```sh
cargo install --locked --git https://github.com/SunDoge/tyle.git --tag v0.3.1 tyle-cli
tyle --version
```

Types are first-class values in Tyle. Save this example as [types.tyl](examples/types.tyl) and run `tyle run types.tyl`.

```tyle
fn select(flag: bool, a: type, b: type) -> type {
    if flag { return a; }
    return b;
}

fn main() -> bool {
    let t = select(false, bool, i64);
    return t == type_of(42);
}
```

The CLI prints `true`. With `flag` set to `false`, `select` returns its second type argument, `i64`, which is also the type of `42`.

## Embed Tyle in Rust

Pin the same release in your application's `Cargo.toml`.

```toml
[dependencies]
tyle = { git = "https://github.com/SunDoge/tyle.git", tag = "v0.3.1" }
```

Follow the [embedding guide](docs/embedding.md) to compile a module, allocate VM workspace, and call a script function. The [Rust bindings guide](docs/BINDINGS.md) covers exposing host types and functions to scripts.

## Build from source

Run these commands from the repository root to try the development version, including [Anvix path dependencies and single-file bundles](docs/MODULES.md#打包离线源码).

```sh
cargo build --release --locked -p tyle-cli
target/release/tyle --version
target/release/tyle doc examples/sdk_config.tyl --name configure
target/release/tyle run examples/quickstart.tyl    # 42
target/release/tyle test examples/quickstart.tyl   # 2 passed, 0 failed
```

The [quickstart example](examples/quickstart.tyl) uses an interface and `Result` to calculate a score. Its tests cover the bonus calculation and rejection of negative scores.

If you use Anvix, run `anvix run :tyle -- run examples/quickstart.tyl` to execute the example, `anvix test :tests` to run the Rust workspace tests, or `anvix run //website:dev` to start the [local documentation site](website/README.md).

## Further reading

Most guides are currently in Simplified Chinese.

| Topic | Guides |
| --- | --- |
| Scripts and dependencies | [CLI and diagnostics](docs/cli.md) · [Modules and Git dependencies](docs/MODULES.md) |
| Language and types | [Language tour](docs/language-tour.md) · [Language reference](docs/LANGUAGE.md) · [Examples](examples/) |
| Integration | [C and C++](crates/ffi/README.md) · [Browsers and Node.js](web/README.md) · [Experimental AOT and Rust interop](docs/aot.md) |
| GUI development | [Plico desktop example](gui/README.md) · [Async network panel](docs/experiments/plico/UPDATES.md) |
| Development | [Testing](docs/testing.md) · [Performance measurements](docs/MEASUREMENTS.md) |

Read the [runtime security boundaries](docs/RUNTIME.md#安全边界) before running untrusted scripts. Tyle does not yet guarantee production-grade isolation, a stable ABI, or compatibility across versions for stored bytecode.

## License

[Apache License 2.0](LICENSE)
