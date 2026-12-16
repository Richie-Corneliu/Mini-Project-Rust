# Smart ATCS Banyumas (Hybrid Rust & Python Engine)

Sistem pemantauan dan penghitungan lalu lintas real-time multi-simpang untuk Kabupaten Banyumas dengan mesin inferensi **Native Rust (`atcs-rs`)** serta paritas penuh modul **Python (`main.py`)** dan aplikasi desktop operator.

## Struktur Proyek

Lihat peta modul lengkap di [docs/STRUKTUR_PROYEK.md](docs/STRUKTUR_PROYEK.md) dan panduan operator di [docs/PANDUAN_OPERASIONAL.md](docs/PANDUAN_OPERASIONAL.md).

```text
Smart-ATCS/
├── config/          # nodes.yaml (registri simpang & zona) & settings.yaml (FSM, model, persistence)
├── docs/            # PANDUAN_OPERASIONAL.md, STRUKTUR_PROYEK.md, docs/design/
├── rust/atcs-rs/    # Mesin utama produksi (Native Rust + WebGIS di rust/atcs-rs/web/)
├── src/ & main.py   # Mesin Python parity (FastAPI + detector + tracker + zone_store)
├── scripts/         # Desktop Control Panel (launcher/), manual_counter.py, benchmark_video.py, evaluate_accuracy.py
├── tests/           # Test suite pytest Python
└── web/             # Aset frontend untuk backend Python
```

## Arsitektur Utama

```text
config/nodes.yaml + config/settings.yaml
        │
        ├──► rust/atcs-rs/ (Native Rust Engine: tokio + axum + ORT CUDA/TensorRT)
        │       ├── RT-DETR batch inference + CB-IoU / Hungarian tracker
        │       ├── Stop-and-Go FSM + Stationary Lock + Cross-Zone Overtake
        │       ├── Liquid Glass WebGIS, CCTV Wall 2×2, SSE Alerts, CSV Harian & Bulanan
        │       └── Daily JSON snapshot + logs/archive/daily_stats_YYYY-MM-DD.json
        │
        └──► main.py + scripts/ (Python Engine, Control Panel, Manual Counter & Bench)
                └── scripts/launcher/atcs_control_panel.py (pilih Rust / Sim / Python + Manual --zone)
```

## Fitur Utama

- **Deteksi & Tracking Kendaraan**: RT-DETR (ONNX Runtime CUDA / TensorRT FP16 / CPU) + size-aware heuristic (`truck_min_area`, `truck_min_height_ratio`, `scale_far`, `scale_near`) + CB-IoU Hungarian tracker + class locking (`motor`, `mobil`, `truk/bus`).
- **Stop-and-Go Motion State Machine & Overtake (`motion_mode: stop_and_go`)**:
  - Menahan counting kendaraan berhenti di antrean lampu merah hingga benar-benar bergerak melewati `resume_displacement_px` atau `creep_displacement_px`.
  - **Stationary Lock** mencegah double count ketika track ID ter-reset saat macet.
  - **Relative-Speed Cabin Suppression** membedakan kabin truk dari mobil yang menyalip/melaju di samping truk.
  - **Cross-Zone Overtake Fallback** merealokasi kendaraan yang menyalip ke lajur/zona berlawanan agar tetap terhitung pada arah geraknya.
- **Manajemen Node Fleksibel (`config/nodes.yaml`)**:
  - Konfigurasi aktif saat ini memantau simpang terkalibrasi (termasuk `node_02` Underpass, `node_03` Kebon Dalem Timur, `node_04` Sutosoman, `node_05` Soekaraja Barat) serta mendukung **CRUD live** dari WebGIS.
  - **Fitur Nonaktifkan Node (`enabled: false`)**: Mematikan worker RTSP/inferensi sementara tanpa menghapus konfigurasi maupun data hitungan harian (`status: NONAKTIF` / `stream_status: INACTIVE`), serta **hapus permanen** yang membersihkan runtime + snapshot hari berjalan tanpa muncul kembali.
- **WebGIS Liquid Glass & Notifikasi Cerdas**:
  - Peta interaktif Leaflet, CCTV Operations Wall (2×2), Diagnostics HUD, Zone Polygon Editor, dan Spotlight Search (`Ctrl+K` / tombol Search).
  - **MACET-Only Alerts + Cooldown 60 detik**: Notifikasi/toast real-time via SSE hanya dipicu saat status lalu lintas masuk kondisi `MACET` (`occupancy >= 65`), meredam alert `PADAT`/info yang berisik.
- **Laporan CSV Harian & Bulanan + Metrik MKJI 1997**:
  - Perhitungan SMP (Motor `0.25`, Mobil `1.0`, Truk/Bus `1.3`), Jam Puncak, dan PHF.
  - Export CSV per-simpang harian & bulanan, serta rekap jaringan harian & bulanan.
- **Alat Validasi Operator (`scripts/manual_counter.py`)**:
  - Mendukung `--node` dan `--zone` serta tab zona interaktif (`Z` / `0-9` / klik) yang sinkron langsung dari Desktop Control Panel (`ATCS Control Panel`).

## Quick Start

### 1. Konfigurasi Environment

```powershell
Copy-Item .env.example .env
# Edit .env: isi CCTV_USER dan CCTV_PASS (jangan pernah commit file .env)
```

Catatan runtime:
- Untuk engine GPU/TensorRT, siapkan model ONNX (mis. `rtdetr-l.onnx`) dan library ONNX Runtime CUDA (`ORT_DYLIB_PATH`) di luar git (keduanya di-ignore oleh `.gitignore`).
- Untuk demo/uji UI tanpa kamera RTSP, gunakan mode `--simulate`.

### 2. Build & Jalankan Backend Rust (`atcs-rs`)

```powershell
# Build release binary
cargo build --release --manifest-path rust/atcs-rs/Cargo.toml

# Jalankan produksi multi-simpang (http://127.0.0.1:8000)
.\rust\atcs-rs\target\release\atcs-rs.exe --api --multi

# Atau mode simulasi tanpa RTSP/GPU
.\rust\atcs-rs\target\release\atcs-rs.exe --api --multi --simulate
```

### 3. Control Panel & Manual Counting

```powershell
# Buka panel kontrol desktop (pilih Engine: Rust Native / Rust Sim / Python, plus node + zona manual counting)
.\.venv\Scripts\python.exe scripts/launcher/atcs_control_panel.py

# Jalankan manual counter langsung per zona
.\.venv\Scripts\python.exe scripts/manual_counter.py --node node_02 --zone "museum BRI"
```

## Endpoint API & Ekspor Laporan

| Endpoint | Method | Fungsi |
|---|---|---|
| `/api/v1/status` | `GET` | Health & ringkasan status server |
| `/api/v1/system/telemetry` | `GET` | Engine, `avg_batch_ms`, jumlah worker & preview |
| `/api/v1/system/shutdown` | `POST` | Graceful shutdown khusus localhost |
| `/api/v1/nodes` | `GET`/`POST` | Daftar simpang (source ter-redact) / tambah simpang |
| `/api/v1/nodes/{id}` | `PUT`/`DELETE` | Ubah / hapus permanen simpang |
| `/api/v1/nodes/{id}/toggle` | `POST` | Aktifkan/nonaktifkan simpang tanpa menghapus data |
| `/api/v1/nodes/{id}/zones` | `PUT`/`POST` | Simpan & terapkan zona poligon live |
| `/api/v1/traffic-data` | `GET` | Snapshot lalu lintas live (`?date=YYYY-MM-DD` untuk historis) |
| `/api/v1/history/dates` | `GET` | Daftar tanggal tersimpan (arsip + hari ini) |
| `/api/v1/stream/events` | `GET` | SSE real-time `snapshot` & `alert` (`critical`/MACET) |
| `/api/v1/alerts` & `/api/v1/alerts/ack` | `GET`/`POST` | Riwayat alert & tandai sudah dibaca |
| `/api/v1/export-csv/{node_id}` | `GET` | Unduh CSV 15-menitan per simpang (`?date=YYYY-MM-DD`) |
| `/api/v1/export-summary-csv` | `GET` | Unduh rekap harian semua simpang + SMP/PHF |
| `/api/v1/export-monthly-csv/{node_id}` | `GET` | Unduh laporan **bulanan** per simpang (`?month=YYYY-MM`) |
| `/api/v1/export-monthly-summary-csv` | `GET` | Unduh rekap **bulanan** semua simpang (`?month=YYYY-MM`) |
| `/api/v1/snapshot/{node_id}` | `GET` | Unduh snapshot JPEG frame terbaru |
| `/api/v1/video-feed/{node_id}` | `GET` | Stream MJPEG live per kamera |

## Pengujian Terverifikasi

```powershell
# Uji unit + integrasi Rust
cargo test --manifest-path rust/atcs-rs/Cargo.toml

# Linting Rust
cargo clippy --manifest-path rust/atcs-rs/Cargo.toml --all-targets

# Uji Python (counter, manual counter, API, kontrol panel)
.\.venv\Scripts\python.exe -m pytest -q
```

### Benchmark Performa Terverifikasi (`node_04.mp4`, 750 frame TensorRT FP16)

| Metrik | Python (`main.py` / FastAPI) | Rust (`atcs-rs` Optimized) | Peningkatan |
|---|---:|---:|---:|
| Throughput Video Clip (`batch=1`) | 46.21 FPS | **71.45 FPS** | **+54.6% (1.55×)** |
| Throughput Video Clip (`batch=4`) | — | **91.99 FPS** | **1.99× vs Python b=1** |
| Concurrency API `/traffic-data` (20w) | 122.1 req/s | **2,551 req/s** | **20.9× lebih cepat** |

## Konfigurasi & Rollback Runbook

### Feature Flag Stop-and-Go (`config/settings.yaml`)
Bagian `counter:` mendukung switching cepat antara mesin state modern dan perilaku klasik:
- `motion_mode: "stop_and_go"` (aktif): Mengaktifkan state machine antrean lampu merah, `stationary_lock`, `cabin_rel_speed_px`, dan `allow_overtake_cross_zone`.
- **Rollback ke mode klasik**: Ubah `motion_mode: "legacy"` di `config/settings.yaml` (atau atur override per-node `motion_mode: legacy` pada node tertentu di `config/nodes.yaml`) lalu restart service.

### Prosedur Henti Aman & Rollback Engine
1. **Shutdown elegan** (agar statistik hari berjalan tersimpan atomik & file binary tidak terkunci):
   ```powershell
   Invoke-RestMethod -Method Post http://127.0.0.1:8000/api/v1/system/shutdown
   ```
2. **Rollback ke Python engine** (bila binary Rust bermasalah di host tertentu):
   ```powershell
   .\.venv\Scripts\python.exe main.py --api --multi
   ```
3. **Reset statistik harian bermasalah**: Hentikan server terlebih dahulu, arsipkan/pindahkan `logs/daily_stats.json`, lalu nyalakan ulang agar sistem membuat file baru secara bersih.
