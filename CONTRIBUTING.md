# Contributing

Working is personal MIT open source maintained by Felipe Lima. Useful patches are welcome on [felipefdl/working](https://github.com/felipefdl/working). By participating, you agree to the [Code of Conduct](CODE_OF_CONDUCT.md).

## Language

American English in code, commits, docs, comments, and PR text.

To add a language, copy [en.yml](crates/core/locales/en.yml) beside it under a BCP 47 name such as `es.yml`. Set `language.name` to the language's own name. Translate the values, not the keys. Keep `%{name}` and other named variables intact. You can move them within the sentence. For counts, use the [plural forms](https://cldr.unicode.org/index/cldr-spec/plural-rules) your language needs, with `.other` as the fallback.

Rebuild with `just demo`, choose the new language in **Settings › Appearance › Language**, then quit and run `just demo` again. Missing messages fall back to English.

## Toolchain

The MSRV, format, and Clippy settings are in [docs/rust-quality.md](docs/rust-quality.md#toolchain-and-configuration).

## Quality gate

From the repository root (with [just](https://github.com/casey/just) installed):

```bash
just check
```

That runs format check, clippy, tests, and supply-chain gates. The contract is [docs/rust-quality.md](docs/rust-quality.md). Do not land work that fails format, clippy, or deny/audit/machete.

Mid-change, `just task <package>` or `just t '<nextest filter>'` covers one crate or a test filter. Completion still needs `just check`.

Working builds for macOS, Linux, and Windows:

- Build prerequisites per system are in [docs/platforms.md](docs/platforms.md#build-prerequisites).
- The gate builds for the machine it runs on, so a change to code behind `#[cfg(target_os = "...")]` also needs clippy and tests on that system. The commands per system, Windows included, are in [docs/rust-quality.md](docs/rust-quality.md#quality-gate).
- On Windows, run the app with `cargo run --release -p working`.

## Conventions

- Conventional commits: `type(scope): subject` (lowercase subject, no trailing period)
- Branches: `type/description` kebab-case
- The UI talks to the core only through `Command` / `Event` on `gchat_core::Core`. HTTP, protobuf, cookies, and the WebChannel stream stay in `gchat-core`.
- Code that differs per system goes behind a seam: a module whose `mod.rs` passes each call to `macos.rs`, `linux.rs`, or `windows.rs` (`crates/app/src/notify/`, `crates/app/src/session/`), or the shared places for keys (`keys.rs`), window chrome (`chrome.rs`), and paths (`crates/core/src/paths.rs`).
- Live runs that should not write to the Google account use `WORKING_READONLY=1` (`just run-readonly`, `just probe`).
- Architecture forks with more than one valid option: ask before implementing

## Git hygiene

- Never commit cookies, MCP tokens, or message text
- Do not add `Co-Authored-By` trailers (including AI tooling attribution)
- Do not amend published history
