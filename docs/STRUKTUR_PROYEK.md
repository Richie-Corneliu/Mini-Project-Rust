# Struktur Proyek Smart ATCS Banyumas

Panduan tata letak direktori, tanggung jawab modul, dan alur data sistem **Smart ATCS** (Native Rust `atcs-rs` + Python Parity).

---

## 1. Tata Letak Direktori Utama

```text
Smart-ATCS/
├── config/                     # Konfigurasi sistem & registri kamera simpang
│   ├── nodes.yaml              # Daftar simpang (id, nama, lat/lng, source, kalibrasi, enabled, zones)
│   └── settings.yaml           # Parameter model, Stop-and-Go FSM, tracker, persistence
├── docs/                       # Dokumentasi teknis, panduan operator, dan desain
│   ├── PANDUAN_OPERASIONAL.md  # SOP operator Control Panel & Manual Counting
│   ├── STRUKTUR_PROYEK.md      # Peta struktur proyek & arsitektur modul (file ini)
│   └── design/
│       └── dishub-institutional-dark.figcraft
├── laporan/                    # Dokumen laporan magang & script generator .docx (terpisah dari runtime)
├── logs/                       # Log runtime & snapshot statistik (gitignored)
│   └── daily_stats.json        # Akumulasi hitungan harian (atomik) + arsip logs/archive/
├── rust/
│   └── atcs-rs/                # Mesin utama produksi (Native Rust: tokio + axum + ort)
│       ├── Cargo.toml          # Manifest Rust + [profile.release] LTO/opt-level=3
│       ├── src/
│       │   ├── main.rs         # CLI entry (--api, --multi, --simulate, --benchmark)
│       │   ├── lib.rs          # Crate module exports
│       │   ├── config.rs       # Loader YAML, atomic write CRUD node, enabled/zones/redaction
│       │   ├── detector.rs     # RT-DETR ORT CUDA/TensorRT + bilinear 2:1 fast-path + zero-copy
│       │   ├── tracker.rs      # CB-IoU Hungarian tracker + class locking
│       │   ├── zone_counter.rs # Counting poligon, Stop-and-Go FSM, overtake & stationary lock
│       │   ├── streamer.rs     # Abstraksi pembaca stream & frame decode
│       │   ├── renderer.rs     # HUD bounding box, trail, poligon, dan encode JPEG/MJPEG
│       │   ├── worker.rs       # FFmpeg reader + BatchInferenceCoordinator + StopSignal worker lifecycle
│       │   ├── sim.rs          # Generator simulasi lalu lintas deterministik (--simulate)
│       │   ├── stats.rs        # Persistence JSON atomik harian/bulanan + remove_node_from_today
│       │   ├── state.rs        # Shared AppState, stream health, NONAKTIF/OFFLINE mapping, purge/deactivate
│       │   ├── api.rs          # Axum REST + SSE + MJPEG + Toggle/CRUD node + Ekspor CSV
│       │   └── bin/
│       │       └── bench_clip.rs # Benchmark video CLI (FPS & latency per stage)
│       ├── tests/
│       │   └── api_tests.rs    # Integrasi Axum API (CRUD, toggle inactive, purge, CSV)
│       └── web/                # Aset WebGIS Liquid Glass yang disajikan langsung oleh atcs-rs
│           ├── index.html
│           ├── css/liquid-glass.css
│           └── js/app.js
├── scripts/                    # Utilitas operator, launcher desktop, dan benchmark
│   ├── launcher/               # GUI Desktop ATCS Control Panel + auto-start Windows
│   │   ├── atcs_control_panel.py
│   │   ├── start_atcs.ps1
│   │   ├── stop_atcs.ps1
│   │   ├── install_autostart.ps1
│   │   ├── Mulai_Smart_ATCS.bat
│   │   └── Matikan_Smart_ATCS.bat
│   ├── manual_counter.py       # Alat validasi manual per simpang & per zona
│   ├── benchmark_video.py      # Benchmark inference/counting video klip via Python
│   ├── evaluate_accuracy.py    # Evaluasi akurasi model & penghitungan
│   ├── live_validate.py        # Validasi langsung dengan hitung manual
│   ├── data_harvester.py       # Pengumpul sampel frame dari kamera
│   └── verify_main_fixes.py    # Script verifikasi parity CLI/main
├── src/                        # Implementasi Python parity (dipakai main.py & pytest)
│   ├── api/server.py           # FastAPI server paritas penuh dengan Rust API
│   ├── core/
│   │   ├── detector.py         # Wrapper RT-DETR/YOLO + size heuristic Python
│   │   └── zone_counter.py     # Zone counter & Stop-and-Go Python
│   ├── stream/
│   │   └── video_streamer.py   # Streamer kamera RTSP/file Python
│   ├── ui/
│   │   └── renderer.py         # Overlay visual & encoder frame Python
│   └── utils/
│       ├── logger.py           # Konfigurasi logging terpusat
│       ├── stats_store.py      # Persistence JSON harian/bulanan Python
│       └── zone_store.py       # CRUD node & zona atomic YAML Python
├── tests/                      # Test suite pytest Python (counter, manual counter, API, launcher)
├── web/                        # Aset WebGIS untuk server Python (`src/api/server.py`)
│   └── command-center/
├── main.py                     # Entry point backend Python
├── requirements.txt            # Dependensi Python
└── README.md                   # Dokumentasi ringkas & quick start
```

---

## 2. Alur Siklus Hidup Node (`config/nodes.yaml`)

1. **Aktif (`enabled: true` / default)**:
   - Worker kamera (`worker.rs` atau `sim.rs`) dijalankan, membaca stream, mengirim batch inferensi ke `BatchInferenceCoordinator`, menghitung kendaraan di zona, dan mempublikasikan status (`LANCAR` / `PADAT` / `MACET` / `OFFLINE` / `RECONNECTING`) ke WebGIS.
2. **Nonaktif (`enabled: false`, via tombol Toggle / `POST /api/v1/nodes/{id}/toggle`)**:
   - Konfigurasi simpang di `config/nodes.yaml` dan akumulasi hitungan harian di `logs/daily_stats.json` **tetap dipertahankan**.
   - Worker kamera/simulasi langsung dihentikan (`StopSignal`), frame preview/tile CCTV dibebaskan, dan API/WebGIS menandai simpang sebagai **`NONAKTIF` (`INACTIVE`)** sehingga tidak membebani CPU/GPU maupun membuka RTSP.
3. **Hapus Permanen (`DELETE /api/v1/nodes/{id}`)**:
   - Menghapus entri dari `config/nodes.yaml`, menghentikan & membunuh handle worker dengan `StopSignal` (mencegah frame *in-flight* menulis ulang state), membersihkan `nodes_state` + cache frame + focus + perintah zona, dan menghapus entri hari berjalan di `logs/daily_stats.json`.
   - Snapshot API `/api/v1/traffic-data` hanya menyusun node yang terdaftar di `config/nodes.yaml`, sehingga node terhapus tidak akan muncul kembali ("anti-resurrection").
