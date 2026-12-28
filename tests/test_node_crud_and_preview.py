"""Unit tests for /api/v1/nodes CRUD, hover preview focus, and CSV name sanitization."""
from __future__ import annotations

import time

import numpy as np
import yaml
from fastapi.testclient import TestClient

import src.api.server as srv

client = TestClient(srv.app)


def test_export_csv_sanitizes_node_name_and_falls_back(monkeypatch):
    srv.nodes_state.pop("node_omnia", None)
    srv.seed_node_data("node_omnia", {"motor": 2, "mobil": 1, "truk": 0, "hourly_counts": {}})
    monkeypatch.setattr(
        srv,
        "_registry",
        lambda: {
            "node_omnia": {"id": "node_omnia", "nama": "Simpang Omnia / Barat!"},
            "node_blank": {"id": "node_blank", "nama": "   "},
        },
    )
    try:
        res1 = client.get("/api/v1/export-csv/node_omnia?date=2026-12-04")
        assert res1.status_code == 200
        assert 'filename="laporan_counting_Simpang_Omnia_Barat_04-12-2026.csv"' in res1.headers["content-disposition"]

        res2 = client.get("/api/v1/export-csv/node_blank?date=2026-12-04")
        assert res2.status_code == 200
        assert 'filename="laporan_counting_node_blank_04-12-2026.csv"' in res2.headers["content-disposition"]
    finally:
        srv.nodes_state.pop("node_omnia", None)


def test_nodes_crud_endpoints_auth_and_lifecycle_hooks(monkeypatch, tmp_path):
    nodes_file = tmp_path / "nodes.yaml"
    nodes_file.write_text(
        "# Header comment preserved\nnodes:\n"
        "- id: node_01\n"
        "  nama: Simpang Lama\n"
        "  lat: -7.42\n"
        "  lng: 109.23\n"
        "  source: rtsp://admin:SecretPass@10.0.0.1/stream1\n"
        "  truck_min_area: 14000\n"
        "  scale_far: 0.45\n"
        "  scale_near: 1.85\n"
        "  zones:\n"
        "  - name: zone\n"
        "    polygon: [[10, 10], [200, 10], [200, 200], [10, 200]]\n",
        encoding="utf-8",
    )

    events = []
    srv.register_node_lifecycle_hooks(
        on_create=lambda cfg: events.append(("create", cfg["id"], cfg["source"])),
        on_update=lambda nid, cfg, source_changed=False: events.append(("update", nid, source_changed, cfg["nama"])),
        on_delete=lambda nid: events.append(("delete", nid)),
        nodes_path=nodes_file,
    )
    monkeypatch.setenv("ATCS_API_KEY", "crud-secret-99")
    try:
        # GET /api/v1/nodes returns redacted source and perspective fields
        g = client.get("/api/v1/nodes")
        assert g.status_code == 200
        n1 = g.json()["nodes"][0]
        assert n1["id"] == "node_01"
        assert "SecretPass" not in n1["source"]
        assert "***:***@10.0.0.1/stream1" in n1["source"]
        assert n1["truck_min_area"] == 14000

        # Auth enforced on POST, PUT, DELETE
        assert client.post("/api/v1/nodes", json={"nama": "X", "lat": -7.4, "lng": 109.2, "source": "0"}).status_code == 401
        assert client.put("/api/v1/nodes/node_01", json={"nama": "Y"}).status_code == 401
        assert client.delete("/api/v1/nodes/node_01").status_code == 401

        hdr = {"X-API-Key": "crud-secret-99"}

        # POST auto-generates node_02 and defaults zones/perspective
        c = client.post(
            "/api/v1/nodes",
            headers=hdr,
            json={
                "nama": "Simpang Baru",
                "lat": -7.425123,
                "lng": 109.235456,
                "source": "rtsp://op:pw123@10.0.0.2/ch1",
            },
        )
        assert c.status_code == 201
        created = c.json()["node"]
        assert created["id"] == "node_02"
        assert "pw123" not in created["source"]
        assert len(created["zones"]) == 1
        assert events[-1][0:2] == ("create", "node_02")

        # Duplicate custom ID returns 409
        dup = client.post(
            "/api/v1/nodes",
            headers=hdr,
            json={"id": "node_02", "nama": "Dup", "lat": -7.4, "lng": 109.2, "source": "0"},
        )
        assert dup.status_code == 409

        # Invalid lat returns 400
        bad = client.post(
            "/api/v1/nodes",
            headers=hdr,
            json={"nama": "Bad", "lat": 95.0, "lng": 109.2, "source": "0"},
        )
        assert bad.status_code == 400

        # PUT with empty/redacted source preserves raw credential & reports source_changed=False
        u1 = client.put(
            "/api/v1/nodes/node_01",
            headers=hdr,
            json={"nama": "Simpang Lama Edited", "source": "rtsp://***:***@10.0.0.1/stream1", "lat": -7.421},
        )
        assert u1.status_code == 200
        assert u1.json()["source_changed"] is False
        assert u1.json()["node"]["nama"] == "Simpang Lama Edited"
        raw_yaml = yaml.safe_load(nodes_file.read_text(encoding="utf-8"))
        assert raw_yaml["nodes"][0]["source"] == "rtsp://admin:SecretPass@10.0.0.1/stream1"
        assert events[-1] == ("update", "node_01", False, "Simpang Lama Edited")

        # PUT with new source reports source_changed=True and validates bus fields
        u2 = client.put(
            "/api/v1/nodes/node_01",
            headers=hdr,
            json={
                "source": "rtsp://admin:NewPass@10.0.0.1/stream2",
                "bus_min_area": 9500,
                "bus_min_height_ratio": 0.055,
                "car_min_area": 3200,
            },
        )
        assert u2.status_code == 200
        assert u2.json()["source_changed"] is True
        assert u2.json()["node"]["bus_min_area"] == 9500.0
        assert u2.json()["node"]["bus_min_height_ratio"] == 0.055
        assert u2.json()["node"]["car_min_area"] == 3200.0
        assert events[-1][2] is True

        # Negative bus_min_height_ratio is rejected
        bad_bus = client.put(
            "/api/v1/nodes/node_01",
            headers=hdr,
            json={"bus_min_height_ratio": -0.01},
        )
        assert bad_bus.status_code == 400

        # DELETE shifts active focus and removes node from traffic-data
        client.post("/api/v1/set-focus/node_02", headers=hdr)
        assert srv.get_active_focus() == "node_02"
        d = client.delete("/api/v1/nodes/node_02", headers=hdr)
        assert d.status_code == 200
        assert d.json()["deleted"] == "node_02"
        assert d.json()["active_focus"] == "node_01"
        assert srv.get_active_focus() == "node_01"
        assert events[-1] == ("delete", "node_02")
        assert "node_02" not in client.get("/api/v1/traffic-data").json()["nodes"]

        # Toggle inactive and active on remaining node_01
        t_off = client.post("/api/v1/nodes/node_01/toggle", headers=hdr, json={"enabled": False})
        assert t_off.status_code == 200
        assert t_off.json()["enabled"] is False
        assert events[-1] == ("delete", "node_01")
        td_off = client.get("/api/v1/traffic-data").json()["nodes"]["node_01"]
        assert td_off["enabled"] is False
        assert td_off["status"] == "NONAKTIF"
        assert td_off["stream_status"] == "INACTIVE"
        t_on = client.post("/api/v1/nodes/node_01/toggle", headers=hdr, json={"enabled": True})
        assert t_on.status_code == 200
        assert t_on.json()["enabled"] is True
        assert events[-1][0:2] == ("update", "node_01")

        # Deleting missing node returns 404
        assert client.delete("/api/v1/nodes/node_02", headers=hdr).status_code == 404
        assert "# Header comment preserved" in nodes_file.read_text(encoding="utf-8")
    finally:
        srv.register_node_lifecycle_hooks(None, None, None)
        srv.register_zone_update_hook(None)
        srv.set_focus("none")
        srv.nodes_state.pop("node_01", None)
        srv.nodes_state.pop("node_02", None)


def test_hover_preview_focus_ttl_and_stream_disconnect(monkeypatch):
    nid = "hover_preview_node"
    srv.seed_node_data(nid, {"motor": 1, "mobil": 0, "truk": 0})
    srv.set_focus("none")
    srv.clear_preview_focus()
    try:
        assert srv.get_active_focus() is None
        assert srv.is_node_render_active(nid) is False

        # POST /api/v1/preview-focus sets TTL without changing ACTIVE_FOCUS_NODE
        res = client.post(f"/api/v1/preview-focus/{nid}?ttl=0.5")
        assert res.status_code == 200
        assert srv.get_active_focus() is None
        assert srv.is_preview_focused(nid) is True
        assert srv.is_node_render_active(nid) is True

        # Expired TTL automatically turns off preview render
        assert srv.is_preview_focused(nid, now=time.monotonic() + 1.0) is False

        # generate_video_stream(..., preview=True) activates preview and clears on close
        srv.set_latest_frame(nid, np.zeros((4, 4, 3), dtype=np.uint8))
        gen = srv.generate_video_stream(nid, preview=True)
        chunk = next(gen)
        assert chunk.startswith(b"--frame\r\n")
        assert srv.get_active_focus() is None
        assert srv.is_preview_focused(nid) is True
        gen.close()
        assert srv.is_preview_focused(nid) is False
    finally:
        srv.clear_preview_focus()
        srv.set_focus("none")
        with srv._lock:
            srv.nodes_state.pop(nid, None)
            srv.latest_frames.pop(nid, None)
            srv._frame_seqs.pop(nid, None)
            srv._node_frame_sizes.pop(nid, None)


def test_update_node_preserves_global_bus_calibration_fallback(monkeypatch, tmp_path):
    """In-place _update_node keeps settings.yaml detector.bus_* defaults on nama edit or override clear."""
    import threading
    import main as main_mod
    from src.utils.stats_store import StatsStore

    class _FakeDet:
        def configure_perspective_from_polygons(self, zones):
            return None

    class _FakeStreamer:
        def start(self):
            return None

        def stop(self):
            return None

        def is_frozen(self):
            return False

        def effective_fps(self, default=25.0):
            return 25.0

    class _FakeCounter:
        def __init__(self, bus_min_area, bus_min_height_ratio):
            self._zone_lock = threading.RLock()
            self.zones = []
            self.total = 0
            self.total_by_class = {}
            self.n_frames = 0
            self.bus_min_area = bus_min_area
            self.bus_min_height_ratio = bus_min_height_ratio
            self.bus_promote_max_aspect = 3.0
            self.bus_truck_flip_frames = 4

        def update_thresholds(self, **kwargs):
            return None

        def get_counts_by_direction(self):
            return {}

    class _FakeBatch:
        def __init__(self, *args, **kwargs):
            self._cond = threading.Condition()
            self.max_batch = 1

        def start(self):
            return self

        def stop(self, timeout=5.0):
            return None

    created_counters = []
    observed = []
    stop_hook = []

    def _fake_build_pipeline(node_cfg, zones, source, debug):
        dc = node_cfg["detector"]
        cc = node_cfg.get("counter", {})
        c = _FakeCounter(
            bus_min_area=cc.get("bus_min_area", dc.get("bus_min_area")),
            bus_min_height_ratio=cc.get("bus_min_height_ratio", dc.get("bus_min_height_ratio")),
        )
        created_counters.append(c)
        return _FakeStreamer(), c, None

    def _capture_hooks(on_create=None, on_update=None, on_delete=None, nodes_path=None):
        if on_update is None:
            return None
        c = created_counters[0]
        observed.append(("initial", c.bus_min_area, c.bus_min_height_ratio))

        # 1. Edit nama only (no bus_* keys in node payload) -> keeps global defaults
        on_update("node_01", {"id": "node_01", "nama": "Simpang Renamed"}, source_changed=False)
        observed.append(("nama_only", c.bus_min_area, c.bus_min_height_ratio))

        # 2. Apply explicit per-node overrides
        on_update(
            "node_01",
            {
                "id": "node_01",
                "nama": "Simpang Override",
                "bus_min_area": 11500.0,
                "bus_min_height_ratio": 0.08,
            },
            source_changed=False,
        )
        observed.append(("override", c.bus_min_area, c.bus_min_height_ratio))

        # 3. Clear per-node overrides (explicit None) -> falls back to global defaults
        on_update(
            "node_01",
            {
                "id": "node_01",
                "nama": "Simpang Cleared",
                "bus_min_area": None,
                "bus_min_height_ratio": None,
            },
            source_changed=False,
        )
        observed.append(("cleared", c.bus_min_area, c.bus_min_height_ratio))

        if stop_hook:
            stop_hook[0]()

    monkeypatch.setattr(main_mod, "_build_detector", lambda *a, **kw: _FakeDet())
    monkeypatch.setattr(main_mod, "_build_pipeline", _fake_build_pipeline)
    monkeypatch.setattr(main_mod, "BatchInferenceCoordinator", _FakeBatch)
    monkeypatch.setattr(main_mod, "uvicorn", type("_U", (), {"run": staticmethod(lambda *a, **kw: None)}))
    monkeypatch.setattr(main_mod, "register_shutdown_hook", lambda fn: stop_hook.append(fn) if fn else None)
    monkeypatch.setattr(main_mod, "register_node_lifecycle_hooks", _capture_hooks)
    monkeypatch.setattr(
        main_mod.StatsStore,
        "from_config",
        classmethod(lambda cls, _cfg: StatsStore(tmp_path / "daily_stats.json", min_persist_uptime_seconds=0.0)),
    )
    monkeypatch.setattr(main_mod, "_ai_worker", lambda *a, **kw: None)
    monkeypatch.setattr(main_mod, "_display_worker", lambda *a, **kw: None)

    cfg = {
        "stream": {"source": "0"},
        "zones": [],
        "detector": {
            "bus_min_area": 9000.0,
            "bus_min_height_ratio": 0.055,
        },
        "counter": {},
    }
    nodes = [{"id": "node_01", "nama": "Simpang Awal", "source": "0", "enabled": True}]
    rc = main_mod.run_multi(cfg, nodes, duration=1.0, nodes_path=str(tmp_path / "nodes.yaml"))
    assert rc == 0
    assert observed == [
        ("initial", 9000.0, 0.055),
        ("nama_only", 9000.0, 0.055),
        ("override", 11500.0, 0.08),
        ("cleared", 9000.0, 0.055),
    ]
