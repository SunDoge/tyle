# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.5.0](https://github.com/SunDoge/tyle/compare/v0.4.1...v0.5.0) - 2026-12-29

### Added

- *(compiler)* [**breaking**] require turbofish for explicit generics in expressions and patterns
- *(vm)* add source-aware dbg expressions with host-controlled output
- *(compiler)* support explicit and contextually typed map literals
- *(runtime)* [**breaking**] support scoped tasks, channels and independently polled session tasks
- *(compiler)* load packages and typed configurations from read-only virtual filesystems
- *(config)* load typed settings with collection spreads, raw strings and validation diagnostics

### Other

- merge main and retain host ABI, dbg and generic package tests
- *(tyle)* pin async instance calls on the stack

## [0.4.1](https://github.com/SunDoge/tyle/compare/v0.4.0...v0.4.1) - 2026-12-25

### Added

- *(compiler)* preserve host ABI types in explicitly imported packages
- *(lsp)* resolve explicit host SDK modules without injecting globals
- *(bindings)* derive model snapshots, typed actions and widget adapters
- *(vm)* support typed replies at bidirectional yields

### Fixed

- *(compiler)* keep entry functions out of dependency local scopes

### Other

- centralize reference guides and experiment reports under docs
- *(compiler)* eliminate local references across calls with escape analysis

## [0.4.0](https://github.com/SunDoge/tyle/compare/v0.3.1...v0.4.0) - 2026-12-23

### Added

- *(compiler)* reuse checked packages across incremental builds
- *(bindgen)* generate Rust export catalogs and validate receiver-free interface SDKs
- *(language)* [**breaking**] add explicit references and simplify interface declarations
- *(language)* [**breaking**] add explicit mut parameters and shared Ref field updates
- *(test)* support parameterized cases, static discovery and JSON reports
- *(lsp)* cache diagnostics and symbol indexes with Salsa
- *(analysis)* add source lints, strict checks and host call policies
- *(compiler)* support first-argument pipelines with |>

### Fixed

- *(compiler)* reduce recursive parser stack usage for nested blocks and expressions

### Other

- *(merge)* sync main and align bindgen with workspace 0.3.1
- *(merge)* integrate feat/typed-script-imports into main
- *(vm)* optimize struct field updates and eliminate non-escaping local references

## [0.3.1](https://github.com/SunDoge/tyle/compare/v0.3.0...v0.3.1) - 2026-12-22

### Added

- *(cli)* expose formatter and language server for embedded hosts
- *(cli)* parse commands with usage-rs and expose bundle tree shaking
- *(package)* share verified Git snapshots and vendor locked dependencies
- *(package)* support local path dependencies and portable source bundles
- *(inspect)* analyze reachable host imports and generate Rust bindings
- *(runtime)* add host-controlled output and improve GC under allocation pressure
- add C AOT, bidirectional Rust bindings and typed isolate messaging
- *(bindings)* generate typed Rust callers with #[tyle::import]
- *(vm)* merge optional bytecode loading through verified shared IR
- *(vm)* load verified bytecode without linking the compiler
- *(compiler)* tree shake source bundles from selected entry points
- *(compiler)* support ensure and eager or lazy error context
- *(compiler)* merge Option and Result helpers with current type checking
- *(compiler)* merge optional semicolons for standalone trailing blocks
- *(compiler)* allow standalone trailing blocks to omit semicolons
- *(compiler)* add lazy recovery, conversions and nested Option and Result helpers

### Other

- *(vm)* add runtime feature selection, metered map probes and idle GC steps

## [0.3.0](https://github.com/SunDoge/tyle/compare/v0.2.1...v0.3.0) - 2026-12-20

### Added

- [**breaking**] bind opaque handles through Arc and optimize VM, GC and JIT execution
- add incremental editor analysis, stdin formatting and grouped Rust bindings
- *(ir)* share verified register IR across the VM and Cranelift
- *(jit)* add optional Cranelift execution and elementwise StableHLO lowering

### Other

- deduplicate call lowering, host bindings and test harnesses

## [0.2.1](https://github.com/SunDoge/tyle/compare/v0.2.0...v0.2.1) - 2026-12-19

### Added

- *(vm)* support select, metered incremental GC and compact execution
- *(plico)* integrate host command batches and method blocks with the latest VM
- *(tyle)* support trailing closures, call-site identity and batched host commands

### Fixed

- *(compiler)* keep method blocks off recursive parser frames

### Other

- *(compiler)* reuse the current frame for direct tail recursion

## [0.2.0](https://github.com/SunDoge/tyle/compare/v0.1.0...v0.2.0) - 2026-12-19

### Added

- [**breaking**] streamline Rust bindings and add typed components and fixed arrays
- *(lsp)* complete SDK exports, variants and builders
- *(lsp)* load packages and resolve imported symbols
- *(modules)* [**breaking**] use import for package declarations
- *(modules)* [**breaking**] use string specifiers for module imports
- *(vm)* expose an opt-in profiler for calls and heap growth
- *(lsp)* support file-specific host declarations
- *(plico)* cache reactive rows and benchmark styled panels with async HTTP
- *(plico)* add component-local signals, lifecycle hooks and incremental bindings
- *(language)* [**breaking**] unify defaults and support inferred structs and derived equality
- *(bindings)* pass Rust trait objects directly to typed script calls
- *(signals)* implement reactive state in Tyle with generic cells
- *(compiler)* support host preludes in loader-based projects
- *(bindings)* let hosts bound mapped array output
- *(bindings)* map VM arrays into host values with borrowed fields
- *(bindings)* expose checked test discovery to embedding hosts
- *(compiler)* support named field shorthand and struct updates

### Fixed

- *(vm)* expose pending compaction for host maintenance between frames
- *(profiler)* measure coroutine execution slices

### Other

- license Tyle and its distributions under Apache-2.0
- *(tyle)* [**breaking**] index large modules and reuse typed VM sessions
- *(signals)* specialize cell and closure operations and reuse stable dependencies
- *(bindings)* reuse checked schemas during array conversion
- *(bindings)* decode aggregate fields in one pass
- *(bindings)* validate array element schemas once before decoding
- *(vm)* add opt-in incremental heap reclamation and size-class reuse
- *(compiler)* use expect_err for invalid module imports
- *(vm)* reuse bytecode literals between collections
- *(vm)* reuse empty array storage between collections
- *(compiler)* reuse imported source syntax across compilations
- *(vm)* grow paged heap arenas geometrically within limits
- *(vm)* collect iterator results in linear time
- *(vm)* reuse payloads directly and streamline validated array allocation
- *(vm)* trace typed stack roots, adapt sweep budgets and share heap indices
- *(vm)* reduce peak heap usage and track fixed partition pressure
- *(vm)* specialize verified small array construction
- *(vm)* bound inline import scratch to the value width
- *(workspace)* move Rust workspace members into crates/

## [0.1.0](https://github.com/SunDoge/tyle/releases/tag/v0.1.0) - 2026-12-17

### Other

- *(vm)* centralize trap codes for runtime hosts
- Simplify Tyle builtins, infer enum variants and extend operators and standard library
- Implement Tyle 0.1.0 compiler, verified VM, host bindings and CLI
