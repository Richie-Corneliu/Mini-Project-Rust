# Plan: Separate Bus and Truk into 4-Class Vehicle Taxonomy

Date: 2026-12-28
Baseline: `cargo test` 82 passed (non-ONNX), `cargo clippy` 48 lib warnings / 0 errors, `pytest` 207 passed.
Target: `cargo test` >= 92 passed, `cargo clippy` lib warnings <= 48 / 0 errors, `pytest` >= 215 passed.

## Global Constants (Canonical 4-Class KBBI & MKJI 1997)

| Canonical Key | COCO Class ID | UI / CSV / XLSX Label | HUD Label | MKJI 1997 SMP | Video RGB | Video BGR | Excel Hex | Web Dark Hex | Web Light Hex | Badge Text |
| :--- | :---: | :--- | :---: | :---: | :--- | :--- | :---: | :---: | :---: | :--- |
| `motor` | `3` | `Motor` | `MTR` | `0.25` | `[0,230,64]` | `(64,230,0)` | `#16A34A` | `#22c55e` | `#15803d` | — |
| `mobil` | `2` (incl. Pickup/Angkot/Elf/HiAce) | `Mobil` | `MBL` | `1.0` | `[255,208,0]` | `(0,208,255)` | `#EAB308` | `#fbbf24` | `#b45309` | — |
| `bus` | `5` | `Bus` | `BUS` | `1.3` | `[37,99,235]` | `(235,99,37)` | `#2563EB` | `#38bdf8` | `#0284c7` | `#ffffff` |
| `truk` | `7` | `Truk` | `TRK` | `1.3` | `[255,26,26]` | `(26,26,255)` | `#DC2626` | `#ef4444` | `#be123c` | `#ffffff` |

### Legacy Compatibility Aliases
- Legacy JSON archives missing `"bus"` deserialize with `bus = 0` (`#[serde(default)]` in Rust, `.get("bus", 0)` in Python).
- Legacy class string `"truk/bus"` aliases to `"truk"` (and display label `"Truk/Bus"` maps cleanly without breaking historical archive reads).

## Calibration Defaults

| Parameter | Default | Role |
| :--- | :---: | :--- |
| `bus_min_area` | `12000.0` (matches `truck_min_area` perspective-scaled floor) | Minimum perspective-scaled bbox area (`px^2`) for COCO `5` (`bus`) before demotion to `mobil` |
| `bus_min_height_ratio` | `0.070` (matches `truck_min_height_ratio`) | Minimum bbox height relative to frame height for `bus` eligibility |
| `bus_demote_conf` | `0.70` | Confidence threshold below which undersized `bus` candidates demote to `mobil` |
| `bus_promote_max_aspect` | `3.0` | Maximum `w / h` aspect ratio allowing side-view long `bus` promotion (wider than `truck` `2.0` cap) |
| `bus_truck_flip_frames` | `4` | Hysteresis consecutive-frame threshold required to flip a heavy-locked track between `bus` and `truk` |

## 5 Review Focus Failure Modes & Mitigations

1. **Ping-pong under heavy lock (`bus` <-> `truk`):**
   - A heavy vehicle locked as `bus` or `truk` must not oscillate frame-by-frame when detector logits alternate.
   - Enforce `bus_truck_flip_frames: 4` hysteresis before changing a heavy-locked track's class, and re-evaluate cross-slot reattribution atomically.
2. **Nested `BUS` inside `TRUCK` (duplicate / overlapping heavy boxes):**
   - Container trucks, dump trucks, or articulated trailers can produce an overlapping COCO `5` (`bus`) box inside or overlapping a COCO `7` (`truk`) box.
   - Dedup and cabin/nested suppression must resolve `bus` vs `truk` containment cleanly rather than double-counting both classes.
3. **Side-view long bus aspect (`2.0..=3.0`):**
   - Side-angle buses routinely have `w / h` between `2.0` and `3.0`, exceeding `TRUCK_PROMOTE_MAX_ASPECT` (`2.0`).
   - Apply `bus_promote_max_aspect: 3.0` specifically to `bus` candidates so side-view buses are not misdemoted to `mobil`.
4. **Ghost handover (`bus <-> truk`):**
   - When a tracked heavy vehicle is briefly lost and re-acquired via ghost matching, handover across `bus` and `truk` must preserve heavy-class identity and prevent double-counting.
5. **Cross-slot reattribution + legacy archive `bus=0`:**
   - When a counted track's stable class flips (e.g., `mobil` -> `bus` or `bus` <-> `truk`) across 15-minute WIB slots, decrement the original slot/class and increment the new class without producing underflow.
   - Legacy JSON files lacking `"bus"` must load with `bus = 0`, compute valid SMP (`motor*0.25 + mobil*1.0 + bus*1.3 + truk*1.3`), and generate valid 4-class XLSX XML formulas.

## Execution Units (A–I)

### Unit A (Task 1): Quality Contract & Plan Persistence
- Create `CONSTRAINTS.md`, `AGENTS.md`, and `docs/superpowers/plans/2026-12-28-separate-bus-truck.md`.
- Verify `cargo check --manifest-path rust\atcs-rs\Cargo.toml --all-targets`.

### Unit B (Task 2): Detector & Config Plumbing (Rust + Python)
- Add `BUS_CLS` / separate `bus` vs `truk` class mapping and calibration fields (`bus_min_area`, `bus_min_height_ratio`, `bus_demote_conf`, `bus_promote_max_aspect`, `bus_truck_flip_frames`) in `rust/atcs-rs/src/config.rs`, `rust/atcs-rs/src/detector.rs`, `src/core/detector.py`, and `config/settings.yaml`.
- Preserve `bus_promote_max_aspect: 3.0` side-view bus rule and `bus_demote_conf: 0.70` gate.

### Unit C (Tasks 3+4+5): Zone Counter, Tracker & Heavy-Class Hysteresis (Rust + Python)
- Separate `bus` and `truk` counting, heavy lock, nested `BUS`-inside-`TRUCK` suppression, `bus_truck_flip_frames: 4` hysteresis, ghost handover `bus <-> truk`, and cross-slot reattribution in `rust/atcs-rs/src/zone_counter.rs` and `src/core/zone_counter.py`.
- Cover all 5 review focus failure modes with unit tests.

### Unit D (Task 6): Stats, Legacy JSON Archive Parity & API Schemas (Rust + Python)
- Add `bus` field to `ClassCounts` / stats stores (`rust/atcs-rs/src/stats.rs`, `rust/atcs-rs/src/api.rs`, `rust/atcs-rs/src/state.rs`, `src/utils/stats_store.py`, `src/api/server.py`).
- Ensure backward-compat `bus = 0` default on legacy JSON archives and `"truk/bus"` -> `"truk"` aliasing.
- Update MKJI 1997 SMP calculation: `motor * 0.25 + mobil * 1.0 + bus * 1.3 + truk * 1.3`.

### Unit E (Task 7): XLSX & CSV Report Export + Manual Template Generator
- Update `rust/atcs-rs/src/report_xlsx.rs`, `rust/atcs-rs/src/bin/gen_manual_template.rs`, and Python CSV/XLSX export paths (`src/api/server.py`, `src/utils/stats_store.py`) to output 4 vehicle columns (`Motor`, `Mobil`, `Bus`, `Truk`) with canonical Excel colors (`#16A34A`, `#EAB308`, `#2563EB`, `#DC2626`) and valid 4-class XLSX XML formulas.
- Regenerate `docs/Template_Manual_Counting_ATCS_Dishub.xlsx` if scoped by Unit E.

### Unit F (Task 8): Video Renderer & HUD Overlay (Rust + Python)
- Render separate `BUS` (`[37,99,235]` RGB / `(235,99,37)` BGR) and `TRK` (`[255,26,26]` RGB / `(26,26,255)` BGR) bounding boxes, HUD counters, and white badge text in `rust/atcs-rs/src/renderer.rs`, `rust/atcs-rs/src/worker.rs`, `src/ui/renderer.py`, and `main.py`.

### Unit G (Task 9): WebGIS Dashboard & Command Center UI (Rust Web + Python Web)
- Update `rust/atcs-rs/web/` (`index.html`, `css/tokens.css`, `css/liquid-glass.css`, `js/app.js`) and `web/command-center/` (`index.html`, `css/style.css`, `js/app.js`) with 4-class telemetry cards, charts, manual counter controls, and dark/light canonical colors (`Bus`: `#38bdf8` / `#0284c7`, `Truk`: `#ef4444` / `#be123c`, white badge text).

### Unit H (Task 10): Simulator & Benchmarks Parity
- Update `rust/atcs-rs/src/sim.rs` and `rust/atcs-rs/src/bin/bench_clip.rs` (plus any Python simulation/benchmark helpers) for 4-class output parity.

### Unit I (Task 11): End-to-End Integration Verification & Final Gate Audit
- Run full verification suite:
  - `cargo check --manifest-path rust\atcs-rs\Cargo.toml --all-targets`
  - `cargo clippy --manifest-path rust\atcs-rs\Cargo.toml --all-targets` (0 errors, lib warnings <= 48)
  - `cargo test --manifest-path rust\atcs-rs\Cargo.toml -- --skip test_onnx_smoke_if_present` (>= 92 passed, 0 failed)
  - `.\.venv\Scripts\python.exe -m pytest -q` (>= 215 passed, 0 failed)
- Audit `CONSTRAINTS.md` compliance across all changed files.
