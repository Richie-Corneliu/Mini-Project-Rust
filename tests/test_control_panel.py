"""Headless unit tests for scripts/launcher/atcs_control_panel.py."""
from __future__ import annotations

from pathlib import Path

from scripts.launcher.atcs_control_panel import (
    ALL_ZONES_LABEL,
    ATCSControlPanelApp,
    ATCSController,
    ENGINE_PYTHON,
    ENGINE_RUST,
    ENGINE_RUST_SIM,
    STATE_OFF,
    STATE_RUNNING,
    STATE_STARTING,
    STATUS_META,
    find_rust_binary,
    format_node_choice,
    format_zone_choice,
    load_node_choices,
    load_node_zone_choices,
)


class _DummyProc:
    def __init__(self, pid: int = 43210, alive: bool = True):
        self.pid = pid
        self.alive = alive
        self.terminated = False

    def poll(self):
        return None if self.alive else 1

    def terminate(self):
        self.terminated = True
        self.alive = False


def test_state_machine_off_starting_running_off(tmp_path: Path):
    state = {"healthy": False, "pid_alive": False, "shutdown_calls": 0}
    proc = _DummyProc(pid=55123, alive=True)

    def fake_spawn(_root):
        state["pid_alive"] = True
        return proc

    def fake_shutdown(_url):
        state["shutdown_calls"] += 1
        state["healthy"] = False
        state["pid_alive"] = False
        proc.alive = False
        return True

    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: state["healthy"],
        shutdown_poster=fake_shutdown,
        process_spawner=fake_spawn,
        pid_checker=lambda pid: pid == 55123 and state["pid_alive"],
        pid_terminator=lambda _pid: False,
        sleeper=lambda _s: None,
    )

    assert ctrl.state == STATE_OFF
    r0 = ctrl.refresh_status()
    assert r0["state"] == STATE_OFF
    assert r0["just_started"] is False

    res_start = ctrl.start()
    assert res_start["ok"] is True
    assert res_start["state"] == STATE_STARTING
    assert ctrl.read_pid() == 55123

    r_wait = ctrl.refresh_status()
    assert r_wait["state"] == STATE_STARTING
    assert r_wait["just_started"] is False

    state["healthy"] = True
    r_ready = ctrl.refresh_status()
    assert r_ready["state"] == STATE_RUNNING
    assert r_ready["just_started"] is True

    # Browser auto-open fires only once per start transition
    r_steady = ctrl.refresh_status()
    assert r_steady["state"] == STATE_RUNNING
    assert r_steady["just_started"] is False

    res_stop = ctrl.stop()
    assert res_stop["ok"] is True
    assert res_stop["state"] == STATE_OFF
    assert res_stop["api_called"] is True
    assert res_stop["forced"] is False
    assert state["shutdown_calls"] == 1
    assert not ctrl.pid_file.exists()


def test_detects_already_running_backend_without_spawning(tmp_path: Path):
    spawned = []
    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: True,
        shutdown_poster=lambda _url: True,
        process_spawner=lambda root: spawned.append(root) or _DummyProc(),
    )

    r = ctrl.refresh_status()
    assert r["state"] == STATE_RUNNING
    assert r["just_started"] is False

    s = ctrl.start()
    assert s["ok"] is True
    assert s["state"] == STATE_RUNNING
    assert s["already_running"] is True
    assert s["open_browser"] is True
    assert spawned == []


def test_start_early_exit_reverts_to_off_with_error(tmp_path: Path):
    proc = _DummyProc(pid=77111, alive=False)
    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        process_spawner=lambda _root: proc,
        pid_checker=lambda _pid: False,
    )

    res = ctrl.start()
    assert res["state"] == STATE_STARTING
    assert ctrl.pid_file.exists()

    r = ctrl.refresh_status()
    assert r["state"] == STATE_OFF
    assert "Proses berhenti" in r["error"]
    assert not ctrl.pid_file.exists()


def test_stop_terminates_hung_process_after_timeout(tmp_path: Path):
    proc = _DummyProc(pid=88222, alive=True)
    terminated_pids = []
    now = {"t": 0.0}

    def fake_clock():
        return now["t"]

    def fake_sleep(dt):
        now["t"] += dt

    def fake_terminate(pid):
        terminated_pids.append(pid)
        proc.alive = False
        return True

    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        shutdown_poster=lambda _url: False,
        process_spawner=lambda _root: proc,
        pid_checker=lambda pid: pid == 88222 and proc.alive,
        pid_terminator=fake_terminate,
        clock=fake_clock,
        sleeper=fake_sleep,
        stop_timeout_sec=2.0,
    )

    ctrl.start()
    res = ctrl.stop()
    assert res["state"] == STATE_OFF
    assert res["forced"] is True
    assert proc.terminated or 88222 in terminated_pids
    assert not ctrl.pid_file.exists()


def test_status_meta_matches_ui_spec():
    assert STATUS_META[STATE_OFF]["badge"] == "STATUS: OFF"
    assert STATUS_META[STATE_OFF]["headline"] == "Project diberhentikan"
    assert STATUS_META[STATE_STARTING]["badge"] == "STATUS: MENYALAKAN"
    assert STATUS_META[STATE_RUNNING]["badge"] == "STATUS: RUNNING"
    assert STATUS_META[STATE_RUNNING]["headline"] == "Program dinyalakan"


def test_load_node_choices_reads_yaml_and_falls_back(tmp_path: Path):
    assert load_node_choices(tmp_path) == []

    cfg_dir = tmp_path / "config"
    cfg_dir.mkdir(parents=True)
    (cfg_dir / "nodes.yaml").write_text(
        "nodes:\n"
        "  - id: node_01\n"
        "    nama: Simpang Omnia\n"
        "  - id: node_02\n",
        encoding="utf-8",
    )

    choices = load_node_choices(tmp_path)
    assert choices == [("node_01", "Simpang Omnia"), ("node_02", "node_02")]
    assert format_node_choice("node_01", "Simpang Omnia") == "node_01 - Simpang Omnia"
    assert format_node_choice("node_02", "node_02") == "node_02"


def test_start_manual_counting_command_prevents_duplicates_and_resets(tmp_path: Path):
    spawned_cmds = []
    manual_proc = _DummyProc(pid=99101, alive=True)

    def fake_manual_spawn(cmd, root):
        spawned_cmds.append((cmd, root))
        return manual_proc

    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        manual_spawner=fake_manual_spawn,
    )

    res1 = ctrl.start_manual_counting("node_02")
    assert res1["ok"] is True
    assert res1["running"] is True
    assert res1["already_running"] is False
    assert res1["node_id"] == "node_02"
    assert str(ctrl.manual_script) in res1["cmd"]
    assert "--api-url" in res1["cmd"]
    assert "--node" in res1["cmd"] and "node_02" in res1["cmd"]
    assert len(spawned_cmds) == 1
    assert ctrl.is_manual_counting_running() is True

    # Polling reflects active manual counting without touching main.py state
    poll_active = ctrl.refresh_status()
    assert poll_active["state"] == STATE_OFF
    assert poll_active["manual_running"] is True
    assert poll_active["manual_node_id"] == "node_02"

    # Second launch while active is blocked (no duplicate window)
    res2 = ctrl.start_manual_counting("node_01")
    assert res2["ok"] is False
    assert res2["already_running"] is True
    assert res2["running"] is True
    assert len(spawned_cmds) == 1

    # Simulate user closing OpenCV window (ESC / X)
    manual_proc.alive = False
    poll_closed = ctrl.refresh_status()
    assert poll_closed["manual_running"] is False
    assert poll_closed["manual_node_id"] is None

    # Can launch again cleanly without --node when node_id is None
    manual_proc2 = _DummyProc(pid=99102, alive=True)
    ctrl._custom_manual_spawner = lambda cmd, root: spawned_cmds.append((cmd, root)) or manual_proc2
    res3 = ctrl.start_manual_counting(None)
    assert res3["ok"] is True
    assert "--node" not in res3["cmd"]


def test_stop_manual_counting_cleans_up_running_process(tmp_path: Path):
    manual_proc = _DummyProc(pid=99202, alive=True)
    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        manual_spawner=lambda _cmd, _root: manual_proc,
    )

    assert ctrl.stop_manual_counting() is False
    ctrl.start_manual_counting("node_01")
    assert ctrl.stop_manual_counting() is True
    assert manual_proc.terminated is True
    assert ctrl.is_manual_counting_running() is False


def test_rust_binary_detection_modes_and_telemetry(tmp_path: Path):
    assert find_rust_binary(tmp_path) is None
    ctrl_py = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
    )
    assert ctrl_py.engine_mode == ENGINE_PYTHON
    assert "main.py" in ctrl_py.build_server_cmd()

    # Create fake release binary
    rel_dir = tmp_path / "rust" / "atcs-rs" / "target" / "release"
    rel_dir.mkdir(parents=True)
    exe = rel_dir / "atcs-rs.exe"
    exe.write_bytes(b"MZ")

    assert find_rust_binary(tmp_path) == exe
    fake_tel = {"engine": "SimulatedPipeline", "avg_batch_ms": 6.8, "active_workers": 4}
    ctrl_rs = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: True,
        telemetry_fetcher=lambda _url: fake_tel,
    )
    assert ctrl_rs.engine_mode == ENGINE_RUST
    assert ctrl_rs.build_server_cmd() == [str(exe), "--api", "--multi"]
    assert ctrl_rs.build_server_cmd(ENGINE_RUST_SIM) == [str(exe), "--api", "--multi", "--simulate"]
    status = ctrl_rs.refresh_status()
    assert status["state"] == STATE_RUNNING
    assert status["telemetry"] == fake_tel


def test_load_node_zone_choices_and_format(tmp_path: Path):
    assert load_node_zone_choices(tmp_path) == {}

    cfg_dir = tmp_path / "config"
    cfg_dir.mkdir(parents=True)
    (cfg_dir / "nodes.yaml").write_text(
        "nodes:\n"
        "  - id: node_01\n"
        "    nama: Simpang Satu\n"
        "    zones:\n"
        "      - name: utama\n"
        "        polygon: [[0, 0], [10, 0], [10, 10]]\n"
        "  - id: node_02\n"
        "    nama: Underpass\n"
        "    zones:\n"
        "      - id: zone_1\n"
        "        name: museum BRI\n"
        "        direction: up\n"
        "        polygon: [[0, 0], [10, 0], [10, 10]]\n"
        "      - id: zone_2\n"
        "        name: Bundaran Stasiun\n"
        "        direction: down\n"
        "        polygon: [[0, 0], [10, 0], [10, 10]]\n",
        encoding="utf-8",
    )

    zmap = load_node_zone_choices(tmp_path)
    assert zmap == {
        "node_01": [("utama", "all")],
        "node_02": [("museum BRI", "up"), ("Bundaran Stasiun", "down")],
    }
    assert format_zone_choice("utama", "all") == "utama"
    assert format_zone_choice("museum BRI", "up") == "museum BRI (up)"
    assert ALL_ZONES_LABEL == "Semua Zona (Total Node)"


def test_start_manual_counting_passes_zone_flag_and_clears(tmp_path: Path):
    spawned_cmds = []
    manual_proc = _DummyProc(pid=99303, alive=True)
    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        manual_spawner=lambda cmd, root: spawned_cmds.append(cmd) or manual_proc,
    )

    res = ctrl.start_manual_counting("node_02", zone_name="museum BRI")
    assert res["ok"] is True
    assert res["node_id"] == "node_02"
    assert res["zone"] == "museum BRI"
    assert "--node" in res["cmd"] and "node_02" in res["cmd"]
    idx_zone = res["cmd"].index("--zone")
    assert res["cmd"][idx_zone + 1] == "museum BRI"

    poll = ctrl.refresh_status()
    assert poll["manual_running"] is True
    assert poll["manual_node_id"] == "node_02"
    assert poll["manual_zone"] == "museum BRI"

    assert ctrl.stop_manual_counting() is True
    assert ctrl.manual_zone is None

    manual_proc2 = _DummyProc(pid=99304, alive=True)
    ctrl._custom_manual_spawner = lambda cmd, root: spawned_cmds.append(cmd) or manual_proc2
    res_all = ctrl.start_manual_counting("node_02", zone_name=None)
    assert res_all["ok"] is True
    assert res_all["zone"] is None
    assert "--zone" not in res_all["cmd"]


def test_control_panel_app_zone_dropdown_sync_and_launch(tmp_path: Path):
    cfg_dir = tmp_path / "config"
    cfg_dir.mkdir(parents=True)
    (cfg_dir / "nodes.yaml").write_text(
        "nodes:\n"
        "  - id: node_01\n"
        "    nama: Simpang Satu\n"
        "    zones:\n"
        "      - name: utama\n"
        "  - id: node_02\n"
        "    nama: Underpass\n"
        "    zones:\n"
        "      - name: museum BRI\n"
        "        direction: up\n"
        "      - name: Bundaran Stasiun\n"
        "        direction: down\n",
        encoding="utf-8",
    )

    class _FakeVar:
        def __init__(self, value=""):
            self.value = value

        def get(self):
            return self.value

        def set(self, value):
            self.value = value

    class _FakeCombo:
        def __init__(self):
            self.opts = {}

        def configure(self, **kw):
            self.opts.update(kw)

    launched = []
    ctrl = ATCSController(
        project_root=tmp_path,
        health_checker=lambda _url: False,
        manual_spawner=lambda cmd, _r: launched.append(cmd) or _DummyProc(pid=99401),
    )

    fake_app = ATCSControlPanelApp.__new__(ATCSControlPanelApp)
    fake_app.root = None
    fake_app.controller = ctrl
    fake_app._node_choices = load_node_choices(tmp_path)
    fake_app._node_zones_map = load_node_zone_choices(tmp_path)
    fake_app._nodes_yaml_mtime = fake_app._read_nodes_mtime()
    fake_app._choice_to_node_id = {}
    fake_app._choice_to_zone_name = {}
    fake_app.manual_node_var = _FakeVar()
    fake_app.manual_zone_var = _FakeVar(ALL_ZONES_LABEL)
    fake_app.manual_combo = _FakeCombo()
    fake_app.manual_zone_combo = _FakeCombo()
    fake_app.btn_manual = _FakeCombo()
    fake_app.manual_status_label = _FakeCombo()

    fake_app._apply_node_choices_to_combo(preserve_node=False)
    fake_app._refresh_manual_zone_combo(preserve_zone=False)
    assert fake_app.manual_node_var.get() == "node_01 - Simpang Satu"
    assert fake_app.manual_zone_combo.opts["values"] == [ALL_ZONES_LABEL, "utama"]

    fake_app.manual_node_var.set("node_02 - Underpass")
    fake_app._on_manual_node_changed()
    assert fake_app.manual_zone_combo.opts["values"] == [
        ALL_ZONES_LABEL,
        "museum BRI (up)",
        "Bundaran Stasiun (down)",
    ]

    fake_app.manual_zone_var.set("Bundaran Stasiun (down)")
    fake_app._handle_manual_counting_click()
    assert len(launched) == 1
    assert "--node" in launched[0] and "node_02" in launched[0]
    assert "--zone" in launched[0] and "Bundaran Stasiun" in launched[0]
    assert fake_app.btn_manual.opts["state"] == "disabled"

    # Simulate nodes.yaml update adding a 3rd zone while idle -> reloads cleanly
    (cfg_dir / "nodes.yaml").write_text(
        "nodes:\n"
        "  - id: node_02\n"
        "    nama: Underpass\n"
        "    zones:\n"
        "      - name: museum BRI\n"
        "        direction: up\n"
        "      - name: Bundaran Stasiun\n"
        "        direction: down\n"
        "      - name: Jalan Baru\n"
        "        direction: left\n",
        encoding="utf-8",
    )
    fake_app._nodes_yaml_mtime = -1.0
    fake_app._maybe_reload_nodes_yaml()
    assert fake_app.manual_zone_combo.opts["values"] == [
        ALL_ZONES_LABEL,
        "museum BRI (up)",
        "Bundaran Stasiun (down)",
        "Jalan Baru (left)",
    ]
    assert fake_app.manual_zone_var.get() == "Bundaran Stasiun (down)"
