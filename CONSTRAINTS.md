# Constraints

Last reviewed: 2026-12-28

## Floor (always enforced, no setup required)
- No new suppression comments: `#[allow(...)]` (without justification), `# noqa`, `# type: ignore`, `@ts-ignore`, `eslint-disable`
- No unimplemented stubs: `todo!()`, `unimplemented!()`, `NotImplementedError`, empty `catch {}` / `except: pass`
- No skipped or deleted tests without a reason in the commit message
- No secrets in source
- Never modify `laporan/` or `.onnx`/`.pt` model weights during feature work
- This file does not get weakened to make a change pass

## Enforced with numbers
| Dimension | Rule | Checked by | Runs at |
| :--- | :--- | :--- | :--- |
| Rust compile | Zero compile errors | `cargo check --manifest-path rust\atcs-rs\Cargo.toml --all-targets` | every edit |
| Rust lint | Zero errors, lib warnings <= 48, 0 new warnings in touched files | `cargo clippy --manifest-path rust\atcs-rs\Cargo.toml --all-targets` | task end |
| Rust tests | Zero failures, >= 92 passed after Bus/Truk split (baseline 82) | `cargo test --manifest-path rust\atcs-rs\Cargo.toml -- --skip test_onnx_smoke_if_present` | task end |
| Python tests | Zero failures, >= 215 passed after Bus/Truk split (baseline 207) | `.\.venv\Scripts\python.exe -m pytest -q` | task end |
| Legacy JSON & XLSX parity | Backward-compat `bus=0` default & valid 4-class XLSX XML formulas | Dedicated Rust + Python unit/integration tests | task end |

## Measured, not yet enforced
| Metric | Baseline (2026-12-28) | Direction |
| :--- | :--- | :--- |
| Rust clippy lib warnings | 48 | must not grow |
| Rust tests (non-ONNX) | 82 | must not fall (target >= 92 post-split) |
| Python pytest tests | 207 | must not fall (target >= 215 post-split) |

## Exceptions
Maximum lifetime: 90 days.

| ID | Rule | Path | Reason | Owner | Expires |
| :--- | :--- | :--- | :--- | :--- | :--- |
