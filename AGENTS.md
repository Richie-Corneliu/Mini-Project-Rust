# AGENTS.md

**Mandatory first rule:** Read `CONSTRAINTS.md` before writing code. Do not weaken it to make a change pass.

## Tech Stack
- **Rust 2024** (`rust/atcs-rs`): `axum` 0.8, `tokio` 1, `ort` 2.0-rc.15, `rust_xlsxwriter` 0.106
- **Python 3.11 parity** (`src/`, `main.py`): FastAPI, `supervision`, OpenCV, `pytest`
- **WebGIS UI** (`rust/atcs-rs/web/` & `web/command-center/`): Vanilla JS / HTML / CSS

## Shell & Commands
- **Shell:** Windows PowerShell 5.1 — use `;` for command chaining (never `&&` or `||`).
- **Rust compile:** `cargo check --manifest-path rust\atcs-rs\Cargo.toml --all-targets`
- **Rust lint:** `cargo clippy --manifest-path rust\atcs-rs\Cargo.toml --all-targets`
- **Rust tests:** `cargo test --manifest-path rust\atcs-rs\Cargo.toml -- --skip test_onnx_smoke_if_present`
- **Python tests:** `.\.venv\Scripts\python.exe -m pytest -q`
- **Manual XLSX template generator:** `cargo run --manifest-path rust\atcs-rs\Cargo.toml --bin gen_manual_template`

## Canonical 4-Class Taxonomy (KBBI & MKJI 1997)
| Key | COCO ID | UI / CSV / XLSX | HUD | SMP | Video RGB | Video BGR | Excel | Web Dark | Web Light | Badge Text |
| :--- | :---: | :--- | :---: | :---: | :--- | :--- | :---: | :---: | :---: | :--- |
| `motor` | 3 | `Motor` | `MTR` | `0.25` | `[0,230,64]` | `(64,230,0)` | `#16A34A` | `#22c55e` | `#15803d` | — |
| `mobil` | 2 (incl. Pickup/Angkot/Elf/HiAce) | `Mobil` | `MBL` | `1.0` | `[255,208,0]` | `(0,208,255)` | `#EAB308` | `#fbbf24` | `#b45309` | — |
| `bus` | 5 | `Bus` | `BUS` | `1.3` | `[37,99,235]` | `(235,99,37)` | `#2563EB` | `#38bdf8` | `#0284c7` | white |
| `truk` | 7 | `Truk` | `TRK` | `1.3` | `[255,26,26]` | `(26,26,255)` | `#DC2626` | `#ef4444` | `#be123c` | white |

## Boundaries
- Never modify `laporan/`.
- Never modify `.onnx` or `.pt` model weights.
- Keep backward compatibility for legacy JSON archives without `"bus"` key (default `bus = 0`, and alias `"truk/bus"` -> `"truk"`).
