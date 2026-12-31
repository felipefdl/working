# Rust quality bar

Working holds a **maximum** quality bar for Rust. Prefer correct, tested, lint-clean code over speed. Read current official docs for a crate before adopting it. Do not relax gates to land work.

This document is the human-readable contract. The values live in the files the table names.

## Toolchain and configuration

| Field | Value | Lives in |
|-------|-------|----------|
| Edition | 2024 | Root `Cargo.toml` |
| MSRV | Rust 1.101.0 | `rust-version` in root `Cargo.toml`, also in `clippy.toml` |
| Workspace | Virtual root `Cargo.toml`, resolver `"3"` | Root `Cargo.toml` |
| Layout | `crates/core` for the chat engine, `crates/app` for the GPUI application, `crates/meet` for call media | `crates/` |
| Format | `cargo fmt --all`: 120 columns, 2 spaces | `rustfmt.toml` |
| Lints | Rust and Clippy levels; `-D warnings` in CI and local checks | `[workspace.lints]` in root `Cargo.toml`, thresholds and test allows in `clippy.toml` |
| Profiles | Dev, release, and `debugging`, each with the reason for its settings | Root `Cargo.toml` comments |
| Tests | `cargo nextest run --workspace` | `justfile` |
| Supply chain | `cargo deny check` (macOS on aarch64, Linux and Windows on x86_64 and aarch64), `cargo audit`, `cargo machete` | `deny.toml` |
| Aliases | Cargo aliases | `.cargo/config.toml` |

## Lint policy

- `unsafe_code = deny`. Production logic is safe Rust. The only `unsafe` is platform FFI in `crates/app`, and each such file opens with `#![allow(unsafe_code, reason = "...")]`. Third-party crates sit outside this boundary; their unsafe code does not permit unsafe in owned logic.
- Clippy groups `all`, `pedantic`, `nursery`, and `cargo` at **deny**. The allow-list for known noise without safety value is in `[workspace.lints.clippy]`; it is closed, so do not expand it casually.
- Cargo's own `unused_dependencies` lint at **deny** (`[workspace.lints.cargo]`).
- The full Clippy `restriction` group is not enabled. Selected panic and silent-fail lints are denied individually, including:
  - `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `unreachable`
  - `indexing_slicing`, `string_slice`, `as_conversions`
  - `print_stdout`, `print_stderr`, `dbg_macro`
  - `await_holding_lock`, `await_holding_refcell_ref`, `await_holding_invalid_type` (entered tracing spans)
  - `allow_attributes_without_reason`
- Tests can unwrap, expect, panic, print, and index through `allow-*-in-tests` in `clippy.toml`. Production code cannot.
- Prefer `#[expect(..., reason = "...")]` over bare `#[allow(...)]`.
- Public items require rustdoc through `missing_docs = deny`. Generated protobuf in `crates/core/src/proto.rs` is the documented exception.
- Do not weaken workspace lints or turn off deny gates to land a change.
- Every member crate inherits the workspace lints. Inheritance is opt-in, and a crate without it fails the gate:

  ```toml
  [lints]
  workspace = true
  ```

## Conventions

- Public APIs: American English and rustdoc on public items.
- Errors: typed `Error` and `Result`, `?`, no stringly panics on I/O paths.
- Logging: `tracing` only. No `println!` or `eprintln!` in non-test code. `build.rs` may print `cargo:` instructions. The `probe` example is a diagnostic CLI and may print counts.
- Time: UTC for stored and wire times (`Micros` since the Unix epoch). The UI formats those instants in local time.
- Configuration: inject configuration into components. Do not call `std::env::set_var` or `remove_var`.
- Dependencies: established crates only. Check the latest compatible version and current docs before adoption.
- New crates: path under `crates/`, workspace member, and `[lints] workspace = true`.

## Quality gate

Local completion claims and continuous integration run one recipe:

```text
just check
```

That recipe is the gate. It covers the format check, workspace lint inheritance, supply chain, clippy with `-D warnings` on all targets and features, and `cargo nextest run --workspace`. The `justfile` holds the ordered steps; this document holds why the bar is what it is, so a step list here would only drift from it.

There is no `cargo test` fallback for the required nextest gate. An environment without nextest is not ready to run the full gate.

While a change is still in progress, verify the packages it touches with `just task <package>` (clippy plus nextest for one crate) or `just t '<nextest filter>'`. Neither replaces the gate: completion claims still require `just check`.

Clippy and the tests build for the host only. Code behind `#[cfg(target_os = "...")]` compiles on that OS alone, so a change to it also needs a clippy and nextest run on that OS:

- macOS and Linux: `just task <package>`.
- Windows, where the `just` recipes do not run: `cargo clippy -p <package> --all-targets -- -D warnings` and `cargo nextest run -p <package>`.

`.github/workflows/ci.yml` does this on every push to `main` and every pull request: the full gate on macOS, clippy plus the tests on Linux and Windows x64, and a build of the app on Windows Arm64, the release target no other job compiles.

On macOS, XProtect scans the first run of every freshly linked test binary, which can cost more than the compile and does not show in cargo timings. Adding your terminal under System Settings, Privacy and Security, Developer Tools skips that scan; it is a per-developer choice, never a gate requirement. See the [cargo-nextest macOS notes](https://nexte.st/docs/installation/macos/).

Behavior changes also require:

- Tests in the same change for the new path or fixed defect.
- Documentation updates for altered contracts.

## Rules for agents and contributors

1. New public API or adapter contract requires tests in the same change.
2. A new dependency requires current docs review and green deny and audit checks.
3. An architecture fork with more than one valid option requires maintainer input.
4. Do not commit or push unless the user asks.
