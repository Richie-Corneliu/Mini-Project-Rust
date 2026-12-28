"use strict";

const API_BASE = (window.ATCS_API_BASE || (window.location.origin + "/api/v1")).replace(/\/+$/, "");
const OCC_THRESHOLD_PADAT = 20;
const OCC_THRESHOLD_MACET = 65;
const ZONE_PALETTE = ["#22c55e", "#38bdf8", "#eab308", "#f97316", "#a855f7", "#f43f5e"];

const el = {
  liveBadge: document.getElementById("live-badge"),
  liveBadgeText: document.getElementById("live-badge-text"),
  clockTime: document.getElementById("clock-time"),
  clockDate: document.getElementById("clock-date"),
  connBanner: document.getElementById("conn-error-banner"),
  connText: document.getElementById("conn-error-text"),
  connRetryBtn: document.getElementById("conn-retry-btn"),

  btnThemeToggle: document.getElementById("btn-theme-toggle"),
  iconSun: document.getElementById("theme-icon-sun"),
  iconMoon: document.getElementById("theme-icon-moon"),
  btnSpotlight: document.getElementById("btn-spotlight"),
  spotlightModal: document.getElementById("spotlight-modal"),
  spotlightInput: document.getElementById("spotlight-input"),
  spotlightList: document.getElementById("spotlight-list"),
  btnTelemetry: document.getElementById("btn-telemetry"),
  telemetryPillText: document.getElementById("telemetry-pill-text"),
  telemetryPopover: document.getElementById("telemetry-popover"),
  telEp: document.getElementById("tel-ep"),
  telLat: document.getElementById("tel-lat"),
  telWorkers: document.getElementById("tel-workers"),
  telFrames: document.getElementById("tel-frames"),

  btnViewMap: document.getElementById("btn-view-map"),
  btnViewWall: document.getElementById("btn-view-wall"),
  btnAlerts: document.getElementById("btn-alerts"),
  alertBadge: document.getElementById("alert-badge"),
  alertsPopover: document.getElementById("alerts-popover"),
  btnAlertsAck: document.getElementById("btn-alerts-ack"),
  alertsList: document.getElementById("alerts-list"),
  toastStack: document.getElementById("toast-stack"),
  btnExportSummaryMap: document.getElementById("btn-export-summary-map"),
  btnExportMonthlySummaryMap: document.getElementById("btn-export-monthly-summary-map"),
  btnExportSummaryWall: document.getElementById("btn-export-summary-wall"),
  btnExportMonthlySummaryWall: document.getElementById("btn-export-monthly-summary-wall"),
  btnWallBack: document.getElementById("btn-wall-back"),
  viewWall: document.getElementById("view-wall"),
  wallSummaryPill: document.getElementById("wall-summary-pill"),
  wallGrid: document.getElementById("wall-grid"),

  viewMap: document.getElementById("view-map"),
  viewCount: document.getElementById("view-count"),
  segmentedFilter: document.getElementById("segmented-filter"),
  segmentedThumb: document.getElementById("segmented-thumb"),
  filterChips: Array.from(document.querySelectorAll(".filter-chip")),
  filterCountAll: document.getElementById("filter-count-all"),
  filterCountLancar: document.getElementById("filter-count-lancar"),
  filterCountCongested: document.getElementById("filter-count-congested"),
  btnManageNodes: document.getElementById("btn-manage-nodes"),
  btnAddNodeQuick: document.getElementById("btn-add-node-quick"),
  glassSidebar: document.getElementById("glass-sidebar"),
  btnSidebarCollapse: document.getElementById("btn-sidebar-collapse"),
  btnSidebarReopen: document.getElementById("btn-sidebar-reopen"),
  macosDock: document.getElementById("macos-dock"),

  menuCount: document.getElementById("menu-count"),
  totalKendaraan: document.getElementById("total-kendaraan"),
  totalSimpang: document.getElementById("total-simpang"),
  splitMotor: document.getElementById("class-split-motor"),
  splitMobil: document.getElementById("class-split-mobil"),
  splitBus: document.getElementById("class-split-bus"),
  splitTruk: document.getElementById("class-split-truk"),
  menuList: document.getElementById("menu-list"),

  hoverPopup: document.getElementById("marker-hover-popup"),
  hoverName: document.getElementById("hover-node-name"),
  hoverBadge: document.getElementById("hover-stream-badge"),
  hoverVideoWrap: document.getElementById("hover-video-wrap"),
  hoverVideoEmpty: document.getElementById("hover-video-empty"),
  hoverMotor: document.getElementById("hover-motor"),
  hoverMobil: document.getElementById("hover-mobil"),
  hoverBus: document.getElementById("hover-bus"),
  hoverTruk: document.getElementById("hover-truk"),

  mapPickBanner: document.getElementById("map-pick-banner"),
  pickCoordReadout: document.getElementById("pick-coord-readout"),
  pickConfirmBtn: document.getElementById("pick-confirm-btn"),
  pickCancelBtn: document.getElementById("pick-cancel-btn"),

  backBtn: document.getElementById("back-btn"),
  panelPlace: document.getElementById("panel-place"),
  camChip: document.getElementById("cam-chip"),
  videoStage: document.getElementById("video-stage"),
  feed: document.getElementById("stage-video"),
  zoneCanvas: document.getElementById("zone-canvas"),
  streamOverlay: document.getElementById("stream-overlay"),

  resetBtn: document.getElementById("reset-counter-btn"),
  toggleRecordBtn: document.getElementById("toggle-record-btn"),
  toggleRecordLabel: document.getElementById("toggle-record-label"),
  toggleDiagBtn: document.getElementById("toggle-diag-btn"),
  toggleDiagLabel: document.getElementById("toggle-diag-label"),
  snapshotBtn: document.getElementById("snapshot-btn"),
  drawZoneBtn: document.getElementById("draw-zone-btn"),
  drawZoneLabel: document.getElementById("draw-zone-label"),
  saveZoneBtn: document.getElementById("save-zone-btn"),
  controlStatus: document.getElementById("control-status"),

  zoneEditorPanel: document.getElementById("zone-editor-panel"),
  zeCanvasHint: document.getElementById("ze-canvas-hint"),
  zeAddBtn: document.getElementById("ze-add-btn"),
  zeZoneList: document.getElementById("ze-zone-list"),
  zeNameInput: document.getElementById("ze-name-input"),
  zeDirSelect: document.getElementById("ze-dir-select"),
  zeSwatches: Array.from(document.querySelectorAll(".ze-swatch")),
  zeUndoBtn: document.getElementById("ze-undo-btn"),
  zeRedrawBtn: document.getElementById("ze-redraw-btn"),

  sumTotal: document.getElementById("sum-total"),
  countMotor: document.getElementById("count-motor"),
  countMobil: document.getElementById("count-mobil"),
  countBus: document.getElementById("count-bus"),
  countTruk: document.getElementById("count-truk"),
  avgHour: document.getElementById("avg-hour"),
  avgBasis: document.getElementById("avg-basis"),
  peakHour: document.getElementById("peak-hour"),
  gauge: document.getElementById("gauge"),
  occValue: document.getElementById("occ-value"),
  gaugeStatus: document.getElementById("gauge-status"),
  occLabel: document.getElementById("occ-label"),
  gaugeFill: document.getElementById("gauge-fill"),
  occNote: document.getElementById("occ-note"),
  mkjiSmpTotal: document.getElementById("mkji-smp-total"),
  mkjiSmpHour: document.getElementById("mkji-smp-hour"),
  mkjiPeakHour: document.getElementById("mkji-peak-hour"),
  mkjiPhf: document.getElementById("mkji-phf"),

  dirSummaryCard: document.getElementById("dir-summary-card"),
  dirSummaryCount: document.getElementById("dir-summary-count"),
  dirSummaryList: document.getElementById("dir-summary-list"),

  btnDatePicker: document.getElementById("btn-date-picker"),
  datePickerLabel: document.getElementById("date-picker-label"),
  btnExportXlsx: document.getElementById("btn-export-xlsx"),
  btnExportCsv: document.getElementById("btn-export-csv"),
  btnExportMonthlyCsv: document.getElementById("btn-export-monthly-csv"),
  calPopover: document.getElementById("cal-popover"),
  calPrev: document.getElementById("cal-prev"),
  calNext: document.getElementById("cal-next"),
  calMonthLabel: document.getElementById("cal-month-label"),
  calTodayBtn: document.getElementById("cal-today-btn"),
  calGrid: document.getElementById("cal-grid"),

  chartSub: document.getElementById("chart-sub"),
  chart: document.getElementById("chart"),
  chartAxis: document.getElementById("chart-axis"),
  slotDirSelect: document.getElementById("slot-dir-select"),
  slotHourSelect: document.getElementById("slot-hour-select"),
  slotBody: document.getElementById("slot-detail-body"),
  slotFoot: document.getElementById("slot-detail-foot"),

  crudModal: document.getElementById("node-crud-modal"),
  crudCloseBtn: document.getElementById("crud-close-btn"),
  crudNewBtn: document.getElementById("crud-new-btn"),
  crudNodeList: document.getElementById("crud-node-list"),
  crudForm: document.getElementById("crud-node-form"),
  crudFormTitle: document.getElementById("crud-form-title"),
  crudModePill: document.getElementById("crud-mode-pill"),
  crudNama: document.getElementById("crud-nama"),
  crudId: document.getElementById("crud-id"),
  crudSource: document.getElementById("crud-source"),
  crudSourceHint: document.getElementById("crud-source-hint"),
  crudPickMapBtn: document.getElementById("crud-pick-map-btn"),
  crudLat: document.getElementById("crud-lat"),
  crudLng: document.getElementById("crud-lng"),
  crudTruckArea: document.getElementById("crud-truck-area"),
  crudHeightRatio: document.getElementById("crud-height-ratio"),
  crudBusArea: document.getElementById("crud-bus-area"),
  crudBusHeightRatio: document.getElementById("crud-bus-height-ratio"),
  crudCarArea: document.getElementById("crud-car-area"),
  crudScaleFar: document.getElementById("crud-scale-far"),
  crudScaleNear: document.getElementById("crud-scale-near"),
  crudDirections: document.getElementById("crud-directions"),
  crudEnabled: document.getElementById("crud-enabled"),
  crudStatus: document.getElementById("crud-status"),
  crudCancelBtn: document.getElementById("crud-cancel-btn"),
};

const nodes = new Map();
const markers = new Map();
const historicalNodes = new Map();
let registryNodes = [];

let selectedId = null;
let currentView = "map";
let statusFilter = "ALL";
let selectedDate = null;
let selectedHour = null;
let selectedDirection = "";
let availableDates = new Set();
let calCursor = new Date();
let sseSource = null;
let fallbackPollTimer = null;
let alertsCache = [];
const wallTiles = new Map();

let map = null;
let tileLayer = null;
let hoverImgEl = null;
let hoverHideTimer = null;

let mapPickActive = false;
let mapPickLatLng = null;
let mapPickMarker = null;
let crudEditingId = null;

let spotlightIndex = 0;
let spotlightItems = [];

const zoneDraw = {
  active: false,
  zones: [],
  selIdx: 0,
  dragPointIdx: -1,
};

const fmtNum = new Intl.NumberFormat("id-ID");

function escapeHtml(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function getApiKey() {
  return sessionStorage.getItem("atcs_api_key") || "";
}

async function apiPost(url, options = {}, allowPrompt = true) {
  const headers = { ...(options.headers || {}) };
  const key = getApiKey();
  if (key) headers["X-API-Key"] = key;
  let res = await fetch(url, { ...options, headers });
  if (res.status === 401 && allowPrompt) {
    const entered = window.prompt("Masukkan API Key operator ATCS:");
    if (entered && entered.trim()) {
      sessionStorage.setItem("atcs_api_key", entered.trim());
      headers["X-API-Key"] = entered.trim();
      res = await fetch(url, { ...options, headers });
    }
  }
  return res;
}

/* ==========================================================================
   Theme Switcher & Live Clock
   ========================================================================== */
function applyTheme(theme) {
  const t = theme === "light" ? "light" : "dark";
  document.documentElement.setAttribute("data-theme", t);
  localStorage.setItem("atcs_theme", t);
  if (el.iconSun && el.iconMoon) {
    el.iconSun.hidden = t === "light";
    el.iconMoon.hidden = t !== "light";
  }
  syncMapTileLayer(t);
}

function syncMapTileLayer(_theme) {
  if (!map || typeof L === "undefined") return;
  if (tileLayer) return;
  tileLayer = L.tileLayer("https://tile.openstreetmap.org/{z}/{x}/{y}.png", {
    maxZoom: 19,
    attribution: "&copy; OpenStreetMap contributors",
  }).addTo(map);
}

function updateClock() {
  const now = new Date();
  const timeStr = now.toLocaleTimeString("id-ID", {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
  const dateStr = now.toLocaleDateString("id-ID", {
    weekday: "short",
    day: "numeric",
    month: "short",
    year: "numeric",
  });
  if (el.clockTime) {
    el.clockTime.textContent = timeStr + " WIB";
    el.clockTime.setAttribute("datetime", now.toISOString());
  }
  if (el.clockDate) el.clockDate.textContent = dateStr;
}

/* ==========================================================================
   Segmented Control Thumb Spring Animation
   ========================================================================== */
function positionSegmentedThumb() {
  if (!el.segmentedFilter || !el.segmentedThumb) return;
  const activeBtn = el.segmentedFilter.querySelector(".filter-chip.is-active");
  if (!activeBtn) return;
  const x = activeBtn.offsetLeft;
  const w = activeBtn.offsetWidth;
  el.segmentedThumb.style.width = `${w}px`;
  el.segmentedThumb.style.transform = `translateX(${x}px)`;
}

/* ==========================================================================
   Leaflet Map & Pins
   ========================================================================== */
function initMap() {
  if (typeof L === "undefined" || map) return;
  map = L.map("map", { zoomControl: true, attributionControl: true }).setView([-7.4235, 109.236], 14);
  const currentTheme = document.documentElement.getAttribute("data-theme") || "dark";
  syncMapTileLayer(currentTheme);

  map.on("click", (ev) => {
    if (!mapPickActive) return;
    mapPickLatLng = ev.latlng;
    if (el.pickCoordReadout) {
      el.pickCoordReadout.textContent = `${ev.latlng.lat.toFixed(6)}, ${ev.latlng.lng.toFixed(6)}`;
    }
    if (el.pickConfirmBtn) el.pickConfirmBtn.disabled = false;
    if (!mapPickMarker) {
      mapPickMarker = L.marker(ev.latlng).addTo(map);
    } else {
      mapPickMarker.setLatLng(ev.latlng);
    }
  });
}

function nodeVolume(n) {
  return (
    (Number(n?.motor) || 0) +
    (Number(n?.mobil) || 0) +
    (Number(n?.bus) || 0) +
    (Number(n?.truk) || 0)
  );
}

function nodeDisplayStatus(n) {
  if (n && n.enabled === false) return "NONAKTIF";
  return n?.online ? n.status || "LANCAR" : "OFFLINE";
}

function matchesFilter(n) {
  if (statusFilter === "ALL") return true;
  if (n && n.enabled === false) return false;
  if (statusFilter === "LANCAR") return n.status === "LANCAR";
  if (statusFilter === "CONGESTED") return n.status === "PADAT" || n.status === "MACET";
  return true;
}

function syncMapMarkers() {
  if (!map || typeof L === "undefined") return;
  const validIds = new Set();

  for (const [id, n] of nodes.entries()) {
    if (typeof n.lat !== "number" || typeof n.lng !== "number" || !matchesFilter(n)) {
      const old = markers.get(id);
      if (old) {
        map.removeLayer(old);
        markers.delete(id);
      }
      continue;
    }
    validIds.add(id);
    const stClass = `st-${nodeDisplayStatus(n)}`;
    const vol = fmtNum.format(nodeVolume(n));
    const html = `<div class="map-node-pin ${stClass}"><span>${escapeHtml(n.nama || id)}</span><span class="tabular">${vol}</span></div>`;
    const icon = L.divIcon({
      className: "",
      html,
      iconSize: null,
      iconAnchor: [48, 16],
    });

    let m = markers.get(id);
    if (!m) {
      m = L.marker([n.lat, n.lng], { icon }).addTo(map);
      m.on("click", () => {
        if (!mapPickActive) openCounting(id);
      });
      m.on("mouseover", (ev) => showHoverPreview(id, ev.originalEvent));
      m.on("mouseout", () => scheduleHideHoverPreview());
      markers.set(id, m);
    } else {
      m.setLatLng([n.lat, n.lng]);
      m.setIcon(icon);
    }
  }

  for (const [id, m] of markers.entries()) {
    if (!validIds.has(id)) {
      map.removeLayer(m);
      markers.delete(id);
    }
  }
}

function showHoverPreview(nodeId, mouseEv) {
  if (hoverHideTimer) {
    clearTimeout(hoverHideTimer);
    hoverHideTimer = null;
  }
  const n = nodes.get(nodeId);
  if (!n || !el.hoverPopup) return;

  el.hoverName.textContent = n.nama || nodeId;
  const inactive = n.enabled === false;
  const st = inactive ? "NONAKTIF" : n.stream_status || (n.online ? "LIVE" : "OFFLINE");
  el.hoverBadge.textContent = st;
  el.hoverBadge.className = `status-pill st-${st}`;
  el.hoverMotor.textContent = fmtNum.format(n.motor || 0);
  el.hoverMobil.textContent = fmtNum.format(n.mobil || 0);
  el.hoverBus.textContent = fmtNum.format(n.bus || 0);
  el.hoverTruk.textContent = fmtNum.format(n.truk || 0);

  if (hoverImgEl) {
    hoverImgEl.src = "";
    hoverImgEl.remove();
    hoverImgEl = null;
  }
  if (el.hoverVideoEmpty) {
    el.hoverVideoEmpty.textContent = inactive ? "Simpang sedang dinonaktifkan" : "Pratinjau memuat...";
    el.hoverVideoEmpty.hidden = false;
  }

  if (!inactive) {
    const img = document.createElement("img");
    img.alt = `Pratinjau ${n.nama || nodeId}`;
    img.onload = () => {
      if (el.hoverVideoEmpty) el.hoverVideoEmpty.hidden = true;
    };
    img.src = `${API_BASE}/video-feed/${encodeURIComponent(nodeId)}?preview=1&t=${Date.now()}`;
    el.hoverVideoWrap.appendChild(img);
    hoverImgEl = img;
  }

  const x = Math.min(window.innerWidth - 284, Math.max(16, (mouseEv?.clientX || 200) + 14));
  const y = Math.min(window.innerHeight - 240, Math.max(82, (mouseEv?.clientY || 200) - 24));
  el.hoverPopup.style.left = `${x}px`;
  el.hoverPopup.style.top = `${y}px`;
  el.hoverPopup.hidden = false;
  el.hoverPopup.setAttribute("aria-hidden", "false");
}

function scheduleHideHoverPreview() {
  if (hoverHideTimer) clearTimeout(hoverHideTimer);
  hoverHideTimer = setTimeout(() => {
    if (hoverImgEl) {
      hoverImgEl.src = "";
      hoverImgEl.remove();
      hoverImgEl = null;
    }
    if (el.hoverPopup) {
      el.hoverPopup.hidden = true;
      el.hoverPopup.setAttribute("aria-hidden", "true");
    }
  }, 120);
}

/* ==========================================================================
   Sidebar Summary + Bottom macOS Camera Dock
   ========================================================================== */
function renderMapPanels() {
  let totalAll = 0;
  let totalMotor = 0;
  let totalMobil = 0;
  let totalBus = 0;
  let totalTruk = 0;
  let liveCount = 0;
  let activeTotal = 0;
  let lancarCount = 0;
  let congestedCount = 0;

  const list = Array.from(nodes.entries());
  for (const [, n] of list) {
    const m = Number(n.motor) || 0;
    const c = Number(n.mobil) || 0;
    const bu = Number(n.bus) || 0;
    const t = Number(n.truk) || 0;
    totalMotor += m;
    totalMobil += c;
    totalBus += bu;
    totalTruk += t;
    totalAll += m + c + bu + t;
    if (n.enabled !== false) {
      activeTotal += 1;
      if (n.online) liveCount += 1;
      if (n.status === "LANCAR") lancarCount += 1;
      if (n.status === "PADAT" || n.status === "MACET") congestedCount += 1;
    }
  }

  if (el.liveBadge && el.liveBadgeText) {
    el.liveBadgeText.textContent =
      list.length === 0
        ? "MENUNGGU NODE"
        : activeTotal === 0
          ? "SEMUA NONAKTIF"
          : `LIVE ${liveCount}/${activeTotal} SIMPANG`;
    el.liveBadge.className = "live-pill";
    if (activeTotal > 0 && liveCount === 0) el.liveBadge.classList.add("is-offline");
    else if (liveCount < activeTotal) el.liveBadge.classList.add("is-degraded");
  }

  if (el.filterCountAll) el.filterCountAll.textContent = String(list.length);
  if (el.filterCountLancar) el.filterCountLancar.textContent = String(lancarCount);
  if (el.filterCountCongested) el.filterCountCongested.textContent = String(congestedCount);
  positionSegmentedThumb();

  if (el.menuCount) el.menuCount.textContent = `${list.length} titik`;
  if (el.totalKendaraan) el.totalKendaraan.textContent = fmtNum.format(totalAll);
  if (el.totalSimpang) el.totalSimpang.textContent = `${liveCount} / ${activeTotal}`;

  const denom = Math.max(totalAll, 1);
  if (el.splitMotor) el.splitMotor.style.width = `${(totalMotor / denom) * 100}%`;
  if (el.splitMobil) el.splitMobil.style.width = `${(totalMobil / denom) * 100}%`;
  if (el.splitBus) el.splitBus.style.width = `${(totalBus / denom) * 100}%`;
  if (el.splitTruk) el.splitTruk.style.width = `${(totalTruk / denom) * 100}%`;

  const filtered = list.filter(([, n]) => matchesFilter(n));
  if (el.menuList) {
    if (filtered.length === 0) {
      el.menuList.innerHTML = `<li class="menu-empty">Tidak ada simpang yang cocok dengan filter.</li>`;
    } else {
      el.menuList.innerHTML = filtered
        .map(([id, n]) => {
          const inactive = n.enabled === false;
          const st = nodeDisplayStatus(n);
          const streamSt = inactive ? "INACTIVE" : n.stream_status || (n.online ? "LIVE" : "OFFLINE");
          const fpsTxt = inactive ? "dijeda" : n.fps ? `${Number(n.fps).toFixed(1)} fps` : "0.0 fps";
          return `<li>
            <button type="button" class="menu-card${inactive ? " is-inactive" : ""}" data-node-id="${escapeHtml(id)}">
              <div class="menu-card-main">
                <span class="menu-card-title">${escapeHtml(n.nama || id)}</span>
                <div class="menu-card-meta">
                  <span class="status-pill st-${escapeHtml(st)}">${escapeHtml(st)}</span>
                  <span>${escapeHtml(streamSt)}</span>
                </div>
              </div>
              <div class="menu-card-right">
                <strong class="menu-card-vol">${fmtNum.format(nodeVolume(n))}</strong>
                <span class="menu-card-fps">${escapeHtml(fpsTxt)}</span>
              </div>
            </button>
          </li>`;
        })
        .join("");

      el.menuList.querySelectorAll(".menu-card").forEach((btn) => {
        btn.addEventListener("click", () => openCounting(btn.dataset.nodeId));
      });
    }
  }

  if (el.macosDock) {
    el.macosDock.innerHTML = list
      .map(([id, n]) => {
        const inactive = n.enabled === false;
        const st = nodeDisplayStatus(n);
        return `<button type="button" class="dock-item${inactive ? " is-inactive" : ""}" data-node-id="${escapeHtml(id)}" title="Buka ${escapeHtml(n.nama || id)}">
          <span class="fdot st-${escapeHtml(st)}" aria-hidden="true"></span>
          <span class="dock-item-name">${escapeHtml(n.nama || id)}</span>
          <span class="dock-item-vol">${fmtNum.format(nodeVolume(n))}</span>
        </button>`;
      })
      .join("");
    el.macosDock.querySelectorAll(".dock-item").forEach((btn) => {
      btn.addEventListener("click", () => openCounting(btn.dataset.nodeId));
    });
  }

  syncMapMarkers();
}

/* ==========================================================================
   View Transitions (Map <-> CCTV Wall <-> Camera Analytics)
   ========================================================================== */
function setViewSwitchActive(mode) {
  el.btnViewMap?.classList.toggle("is-active", mode === "map");
  el.btnViewMap?.setAttribute("aria-selected", String(mode === "map"));
  el.btnViewWall?.classList.toggle("is-active", mode === "wall");
  el.btnViewWall?.setAttribute("aria-selected", String(mode === "wall"));
}

function closeWallStreams() {
  for (const [, refs] of wallTiles.entries()) {
    if (refs.img) refs.img.removeAttribute("src");
  }
  wallTiles.clear();
  if (el.wallGrid) el.wallGrid.innerHTML = "";
}

function openWall() {
  if (selectedId) {
    selectedId = null;
    closeZoneEditor();
    el.feed.removeAttribute("src");
    apiPost(`${API_BASE}/set-focus/none`, { method: "POST" }, false).catch(() => {});
  }
  currentView = "wall";
  setViewSwitchActive("wall");
  el.viewMap?.classList.remove("is-visible");
  el.viewCount?.classList.remove("is-visible");
  el.viewWall?.classList.add("is-visible");
  syncWallTiles();
}

function syncWallTiles() {
  if (currentView !== "wall" || !el.wallGrid) return;
  const list = Array.from(nodes.entries()).filter(([, n]) => n.enabled !== false);
  const seen = new Set();
  let totVol = 0;
  let totSmp = 0;

  for (const [id, n] of list) {
    seen.add(id);
    totVol += nodeVolume(n);
    totSmp += Number(n.smp_total) || 0;
    const st = nodeDisplayStatus(n);
    const fpsTxt = n.fps ? `${Number(n.fps).toFixed(1)} FPS` : "0.0 FPS";
    const smpTxt = (Number(n.smp_total) || 0).toFixed(1);

    let refs = wallTiles.get(id);
    if (!refs) {
      const tile = document.createElement("article");
      tile.className = `wall-tile st-${st}`;
      tile.dataset.nodeId = id;
      tile.innerHTML = `
        <div class="wall-tile-head">
          <span class="wall-cam-label">${escapeHtml(n.nama || id)}</span>
          <span class="status-pill st-${escapeHtml(st)}">${escapeHtml(st)} · ${escapeHtml(fpsTxt)}</span>
        </div>
        <div class="wall-tile-video">
          <img alt="Live ${escapeHtml(n.nama || id)}" decoding="async">
        </div>
        <div class="wall-tile-foot">
          <div class="wall-tile-stats tabular">
            <span>Total <strong data-k="vol">0</strong></span>
            <span>SMP <strong data-k="smp">0.0</strong></span>
            <span>Occ <strong data-k="occ">0</strong></span>
          </div>
          <div class="wall-tile-actions">
            <button type="button" class="wall-action-btn" data-act="snap">Snapshot</button>
            <button type="button" class="wall-action-btn is-primary" data-act="open">Analitik</button>
          </div>
        </div>`;
      const img = tile.querySelector("img");
      img.src = `${API_BASE}/video-feed/${encodeURIComponent(id)}?wall=1&t=${Date.now()}`;
      tile.querySelector(".wall-tile-video").addEventListener("click", () => openCounting(id));
      tile.querySelector('[data-act="open"]').addEventListener("click", () => openCounting(id));
      tile.querySelector('[data-act="snap"]').addEventListener("click", () => {
        window.location.href = `${API_BASE}/snapshot/${encodeURIComponent(id)}`;
      });
      el.wallGrid.appendChild(tile);
      refs = {
        tile,
        img,
        badge: tile.querySelector(".status-pill"),
        label: tile.querySelector(".wall-cam-label"),
        vol: tile.querySelector('[data-k="vol"]'),
        smp: tile.querySelector('[data-k="smp"]'),
        occ: tile.querySelector('[data-k="occ"]'),
      };
      wallTiles.set(id, refs);
    }

    refs.tile.className = `wall-tile st-${st}`;
    refs.label.textContent = n.nama || id;
    refs.badge.className = `status-pill st-${st}`;
    refs.badge.textContent = `${st} · ${fpsTxt}`;
    refs.vol.textContent = fmtNum.format(nodeVolume(n));
    refs.smp.textContent = smpTxt;
    refs.occ.textContent = String(n.occupancy || 0);
  }

  for (const [id, refs] of wallTiles.entries()) {
    if (!seen.has(id)) {
      refs.img?.removeAttribute("src");
      refs.tile?.remove();
      wallTiles.delete(id);
    }
  }

  if (el.wallSummaryPill) {
    el.wallSummaryPill.textContent = `${list.length} kamera · ${fmtNum.format(totVol)} kendaraan · ${totSmp.toFixed(1)} SMP`;
  }
}

function openCounting(id) {
  const n = nodes.get(id);
  if (!n) return;
  closeWallStreams();
  currentView = "count";
  setViewSwitchActive("count");
  selectedId = id;
  selectedDate = null;
  selectedHour = null;
  selectedDirection = "";
  historicalNodes.clear();
  if (el.calPopover) el.calPopover.hidden = true;
  if (el.datePickerLabel) el.datePickerLabel.textContent = "Hari Ini";
  if (el.controlStatus) el.controlStatus.textContent = "";

  el.viewMap.classList.remove("is-visible");
  el.viewWall?.classList.remove("is-visible");
  el.viewCount.classList.add("is-visible");

  if (n.enabled === false) {
    el.feed.removeAttribute("src");
  } else {
    el.feed.src = `${API_BASE}/video-feed/${encodeURIComponent(id)}?t=${Date.now()}`;
    apiPost(`${API_BASE}/set-focus/${encodeURIComponent(id)}`, { method: "POST" }, false).catch(() => {});
  }

  closeZoneEditor();
  renderAnalytics(n);
  loadHistoryDates();
}

function backToMap() {
  closeWallStreams();
  currentView = "map";
  setViewSwitchActive("map");
  selectedId = null;
  closeZoneEditor();
  el.feed.removeAttribute("src");
  apiPost(`${API_BASE}/set-focus/none`, { method: "POST" }, false).catch(() => {});
  el.viewCount.classList.remove("is-visible");
  el.viewWall?.classList.remove("is-visible");
  el.viewMap.classList.add("is-visible");
  setTimeout(() => {
    if (map) map.invalidateSize();
    positionSegmentedThumb();
  }, 240);
}

/* ==========================================================================
   Analytics, Hourly Chart, 15m Table & Calendar
   ========================================================================== */
function activeAnalyticsNode() {
  if (!selectedId) return null;
  if (selectedDate && historicalNodes.has(selectedId)) {
    return historicalNodes.get(selectedId);
  }
  return nodes.get(selectedId) || null;
}

function renderAnalytics(node) {
  if (!node) return;
  const total = nodeVolume(node);
  if (el.panelPlace) el.panelPlace.textContent = node.nama || selectedId;
  if (el.camChip) {
    const inactive = node.enabled === false;
    const fps = inactive
      ? "NONAKTIF"
      : node.fps
        ? `${Number(node.fps).toFixed(1)} FPS`
        : "OFFLINE";
    el.camChip.textContent = `${(selectedId || "").toUpperCase()} · ${fps}`;
    el.camChip.className = `cam-chip st-${inactive ? "NONAKTIF" : node.online ? node.status || "LANCAR" : "MACET"}`;
  }

  if (el.streamOverlay) {
    const inactive = node.enabled === false;
    const reconnecting =
      !inactive && !selectedDate && (!node.online || node.stream_status === "RECONNECTING");
    el.streamOverlay.hidden = !reconnecting;
  }
  if (el.controlStatus && node.enabled === false) {
    el.controlStatus.textContent = "Simpang nonaktif (aktifkan kembali lewat Kelola Simpang).";
  }

  if (el.toggleRecordBtn && el.toggleRecordLabel) {
    const rec = Boolean(node.recording);
    el.toggleRecordBtn.classList.toggle("is-recording", rec);
    el.toggleRecordLabel.textContent = rec ? "Stop Rekam" : "Rekam MP4";
  }

  if (el.toggleDiagBtn && el.toggleDiagLabel) {
    const diag = Boolean(node.diagnostics);
    el.toggleDiagBtn.classList.toggle("is-active", diag);
    el.toggleDiagBtn.setAttribute("aria-pressed", String(diag));
    el.toggleDiagLabel.textContent = diag ? "HUD On" : "Diagnostics";
  }

  el.sumTotal.textContent = fmtNum.format(total);
  el.countMotor.textContent = fmtNum.format(node.motor || 0);
  el.countMobil.textContent = fmtNum.format(node.mobil || 0);
  el.countBus.textContent = fmtNum.format(node.bus || 0);
  el.countTruk.textContent = fmtNum.format(node.truk || 0);

  el.avgHour.textContent = fmtNum.format(node.avg_per_hour || 0);
  el.avgBasis.textContent = node.avg_basis_label || "dari sesi aktif";
  el.peakHour.textContent = fmtNum.format(node.peak_occupancy || 0);

  if (el.mkjiSmpTotal) el.mkjiSmpTotal.textContent = (Number(node.smp_total) || 0).toFixed(1);
  if (el.mkjiSmpHour) el.mkjiSmpHour.textContent = (Number(node.smp_per_hour) || 0).toFixed(1);
  if (el.mkjiPeakHour) el.mkjiPeakHour.textContent = node.peak_hour_label || "-";
  if (el.mkjiPhf) el.mkjiPhf.textContent = typeof node.phf === "number" ? node.phf.toFixed(2) : "-";

  const occ = Number(node.occupancy) || 0;
  const occPct = Math.min(100, Math.round((occ / OCC_THRESHOLD_MACET) * 100));
  const occStatus =
    occ >= OCC_THRESHOLD_MACET ? "MACET" : occ >= OCC_THRESHOLD_PADAT ? "PADAT" : "LANCAR";
  el.occValue.textContent = `${occPct}% (${occ})`;
  el.occLabel.textContent = occStatus;
  el.gauge.className = `gauge st-${occStatus}`;
  el.gaugeStatus.className = `occ-badge st-${occStatus}`;
  el.gaugeFill.style.width = `${occPct}%`;
  el.occNote.textContent =
    occStatus === "MACET"
      ? "Kepadatan tinggi terdeteksi di zona pantau."
      : occStatus === "PADAT"
      ? "Arus kendaraan mulai padat."
      : "Arus lalu lintas terpantau lancar.";

  renderDirectionSummary(node);
  renderHourlyChart(node);
  renderSlotDetail(node);
}

function renderDirectionSummary(node) {
  const dirs = node.by_direction || {};
  const keys = Object.keys(dirs);
  if (keys.length === 0) {
    el.dirSummaryCard.hidden = true;
    return;
  }
  el.dirSummaryCard.hidden = false;
  el.dirSummaryCount.textContent = `${keys.length} jalur`;
  el.dirSummaryList.innerHTML = keys
    .map((k) => {
      const c = dirs[k] || {};
      const t = (c.motor || 0) + (c.mobil || 0) + (c.bus || 0) + (c.truk || 0);
      return `<div class="dir-row">
        <strong>${escapeHtml(k)}</strong>
        <span class="tabular">Mtr ${fmtNum.format(c.motor || 0)} · Mbl ${fmtNum.format(c.mobil || 0)} · Bus ${fmtNum.format(c.bus || 0)} · Trk ${fmtNum.format(c.truk || 0)} · <b>${fmtNum.format(t)}</b></span>
      </div>`;
    })
    .join("");
}

function renderHourlyChart(node) {
  const hc = node.hourly_counts || {};
  let maxTotal = 1;
  for (let h = 0; h < 24; h++) {
    const key = String(h).padStart(2, "0");
    const b = hc[key];
    if (b) {
      const tot = (b.motor || 0) + (b.mobil || 0) + (b.bus || 0) + (b.truk || 0);
      if (tot > maxTotal) maxTotal = tot;
    }
  }

  const currentHour = new Date().getHours();
  if (selectedHour === null) {
    selectedHour = String(currentHour).padStart(2, "0");
  }

  el.chartSub.textContent = selectedDate
    ? `Riwayat tanggal ${selectedDate} (00:00 - 23:00 WIB)`
    : "Hari Ini (00:00 - 23:00 WIB)";

  let barsHtml = "";
  for (let h = 0; h < 24; h++) {
    const key = String(h).padStart(2, "0");
    const b = hc[key] || { motor: 0, mobil: 0, bus: 0, truk: 0 };
    const m = b.motor || 0;
    const c = b.mobil || 0;
    const bu = b.bus || 0;
    const t = b.truk || 0;
    const tot = m + c + bu + t;
    const hPct = tot > 0 ? Math.max(4, Math.round((tot / maxTotal) * 100)) : 2;
    const mPct = tot > 0 ? (m / tot) * 100 : 0;
    const cPct = tot > 0 ? (c / tot) * 100 : 0;
    const buPct = tot > 0 ? (bu / tot) * 100 : 0;
    const tPct = tot > 0 ? (t / tot) * 100 : 0;
    const active = selectedHour === key ? " is-active" : "";

    barsHtml += `<button type="button" class="bar-col${active}" data-hour="${key}" title="Jam ${key}:00 - Total ${tot} (Motor ${m}, Mobil ${c}, Bus ${bu}, Truk ${t})">
      <div class="bar-stack" style="height:${hPct}%">
        <span class="bar-seg-motor" style="height:${mPct}%"></span>
        <span class="bar-seg-mobil" style="height:${cPct}%"></span>
        <span class="bar-seg-bus" style="height:${buPct}%"></span>
        <span class="bar-seg-truk" style="height:${tPct}%"></span>
      </div>
    </button>`;
  }
  el.chart.innerHTML = barsHtml;
  el.chartAxis.innerHTML = "<span>00</span><span>06</span><span>12</span><span>18</span><span>23</span>";

  el.chart.querySelectorAll(".bar-col").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectedHour = btn.dataset.hour;
      renderHourlyChart(node);
      renderSlotDetail(node);
    });
  });
}

function renderSlotDetail(node) {
  const sc = node.slot_counts || {};
  const dirSet = new Set();
  for (const b of Object.values(sc)) {
    if (b && b.by_direction) {
      for (const k of Object.keys(b.by_direction)) dirSet.add(k);
    }
  }
  const prevDir = selectedDirection;
  el.slotDirSelect.innerHTML = `<option value="">Semua Arah</option>`;
  for (const d of Array.from(dirSet).sort()) {
    const opt = document.createElement("option");
    opt.value = d;
    opt.textContent = d;
    el.slotDirSelect.appendChild(opt);
  }
  if (dirSet.has(prevDir)) el.slotDirSelect.value = prevDir;
  else selectedDirection = "";

  if (el.slotHourSelect.options.length !== 24) {
    el.slotHourSelect.innerHTML = "";
    for (let h = 0; h < 24; h++) {
      const key = String(h).padStart(2, "0");
      const opt = document.createElement("option");
      opt.value = key;
      opt.textContent = `${key}:00 - ${key}:59`;
      el.slotHourSelect.appendChild(opt);
    }
  }
  el.slotHourSelect.value = selectedHour || "00";

  let sumM = 0;
  let sumC = 0;
  let sumB = 0;
  let sumT = 0;
  const rows = [0, 15, 30, 45].map((mm) => {
    const key = `${selectedHour}:${String(mm).padStart(2, "0")}`;
    const raw = sc[key] || {};
    const bucket = selectedDirection
      ? (raw.by_direction && raw.by_direction[selectedDirection]) || {}
      : raw;
    const m = bucket.motor || 0;
    const c = bucket.mobil || 0;
    const bu = bucket.bus || 0;
    const t = bucket.truk || 0;
    const tot = m + c + bu + t;
    sumM += m;
    sumC += c;
    sumB += bu;
    sumT += t;
    const endMm = mm + 15;
    const endLabel =
      endMm === 60
        ? `${String((Number(selectedHour) + 1) % 24).padStart(2, "0")}:00`
        : `${selectedHour}:${String(endMm).padStart(2, "0")}`;
    return `<tr>
      <td>${key} - ${endLabel}</td>
      <td>${fmtNum.format(m)}</td>
      <td>${fmtNum.format(c)}</td>
      <td>${fmtNum.format(bu)}</td>
      <td>${fmtNum.format(t)}</td>
      <td><strong>${fmtNum.format(tot)}</strong></td>
    </tr>`;
  });

  el.slotBody.innerHTML = rows.join("");
  el.slotFoot.innerHTML = `<tr>
    <td>Total Jam ${selectedHour}:00</td>
    <td>${fmtNum.format(sumM)}</td>
    <td>${fmtNum.format(sumC)}</td>
    <td>${fmtNum.format(sumB)}</td>
    <td>${fmtNum.format(sumT)}</td>
    <td>${fmtNum.format(sumM + sumC + sumB + sumT)}</td>
  </tr>`;
}

/* ==========================================================================
   Date Picker & CSV Export
   ========================================================================== */
async function loadHistoryDates() {
  try {
    const res = await fetch(`${API_BASE}/history/dates`, { cache: "no-store" });
    if (!res.ok) return;
    const data = await res.json();
    availableDates = new Set(data.dates || []);
    renderCalendar();
  } catch (_) {}
}

async function selectHistoryDate(dateStr) {
  selectedDate = dateStr;
  el.calPopover.hidden = true;
  el.btnDatePicker.setAttribute("aria-expanded", "false");
  el.datePickerLabel.textContent = dateStr || "Hari Ini";

  if (!dateStr) {
    historicalNodes.clear();
    renderAnalytics(nodes.get(selectedId));
    return;
  }
  try {
    const res = await fetch(`${API_BASE}/traffic-data?date=${encodeURIComponent(dateStr)}`, {
      cache: "no-store",
    });
    if (res.ok) {
      const data = await res.json();
      historicalNodes.clear();
      for (const [nid, val] of Object.entries(data.nodes || {})) {
        historicalNodes.set(nid, val);
      }
      renderAnalytics(activeAnalyticsNode());
    }
  } catch (_) {}
}

function renderCalendar() {
  const year = calCursor.getFullYear();
  const month = calCursor.getMonth();
  el.calMonthLabel.textContent = calCursor.toLocaleDateString("id-ID", {
    month: "long",
    year: "numeric",
  });
  const firstDay = new Date(year, month, 1).getDay();
  const daysInMonth = new Date(year, month + 1, 0).getDate();

  let html = "";
  for (let i = 0; i < firstDay; i++) html += "<span></span>";
  for (let d = 1; d <= daysInMonth; d++) {
    const iso = `${year}-${String(month + 1).padStart(2, "0")}-${String(d).padStart(2, "0")}`;
    const has = availableDates.has(iso);
    const sel = selectedDate === iso ? " is-selected" : "";
    html += `<button type="button" class="cal-day${has ? " has-data" : ""}${sel}" data-date="${iso}" ${
      has ? "" : "disabled"
    }>${d}</button>`;
  }
  el.calGrid.innerHTML = html;
  el.calGrid.querySelectorAll(".cal-day[data-date]").forEach((btn) => {
    btn.addEventListener("click", () => selectHistoryDate(btn.dataset.date));
  });
}

/* ==========================================================================
   Interactive Polygon Zone Editor
   ========================================================================== */
function openZoneEditor() {
  const n = nodes.get(selectedId);
  if (!n) return;
  zoneDraw.active = true;
  const rawZones = Array.isArray(n.zones) && n.zones.length > 0 ? n.zones : [];
  const fw = el.feed.naturalWidth || 1280;
  const fh = el.feed.naturalHeight || 720;
  zoneDraw.zones = rawZones.map((z, idx) => {
    const rawPts = z.points || z.polygon || [];
    const isNormalized =
      rawPts.length > 0 &&
      rawPts.every((p) => p[0] >= 0 && p[0] <= 1 && p[1] >= 0 && p[1] <= 1);
    return {
      id: z.id || `zone_${idx + 1}`,
      name: z.name || `Zona ${idx + 1}`,
      direction: z.direction || "all",
      color: z.color || ZONE_PALETTE[idx % ZONE_PALETTE.length],
      points: rawPts.map((p) =>
        isNormalized ? [Number(p[0]), Number(p[1])] : [p[0] / fw, p[1] / fh]
      ),
    };
  });
  if (zoneDraw.zones.length === 0) {
    zoneDraw.zones.push({
      id: "zone_1",
      name: "Utama",
      direction: "all",
      color: ZONE_PALETTE[2],
      points: [],
    });
  }
  zoneDraw.selIdx = 0;
  el.zoneEditorPanel.hidden = false;
  el.saveZoneBtn.hidden = false;
  el.drawZoneBtn.classList.add("is-active");
  el.drawZoneLabel.textContent = "Tutup Editor";
  el.zoneCanvas.classList.add("is-editing");
  el.zoneCanvas.style.cursor = "crosshair";
  fitZoneCanvas();
  renderZoneEditorUI();
  drawZoneCanvas();
  requestAnimationFrame(() => {
    fitZoneCanvas();
    drawZoneCanvas();
  });
}

function closeZoneEditor() {
  zoneDraw.active = false;
  zoneDraw.dragPointIdx = -1;
  el.zoneEditorPanel.hidden = true;
  el.saveZoneBtn.hidden = true;
  el.drawZoneBtn.classList.remove("is-active");
  el.drawZoneLabel.textContent = "Edit Zona";
  el.zoneCanvas.classList.remove("is-editing");
  el.zoneCanvas.style.cursor = "";
  const ctx = el.zoneCanvas.getContext("2d");
  if (ctx) {
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, el.zoneCanvas.width, el.zoneCanvas.height);
  }
}

function fitZoneCanvas() {
  const rect = el.zoneCanvas.getBoundingClientRect();
  const dpr = Math.max(1, window.devicePixelRatio || 1);
  const w = Math.max(1, Math.round(rect.width * dpr));
  const h = Math.max(1, Math.round(rect.height * dpr));
  if (el.zoneCanvas.width !== w || el.zoneCanvas.height !== h) {
    el.zoneCanvas.width = w;
    el.zoneCanvas.height = h;
  }
  const ctx = el.zoneCanvas.getContext("2d");
  if (ctx) ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { cssW: rect.width, cssH: rect.height, dpr };
}

function videoContentBox() {
  const cRect = el.zoneCanvas.getBoundingClientRect();
  const fRect = el.feed.getBoundingClientRect();
  const offX = fRect.left - cRect.left;
  const offY = fRect.top - cRect.top;
  const rw = fRect.width || cRect.width;
  const rh = fRect.height || cRect.height;
  const vw = el.feed.naturalWidth || 1280;
  const vh = el.feed.naturalHeight || 720;
  const scale = Math.min(rw / vw, rh / vh);
  const w = vw * scale;
  const h = vh * scale;
  return { x: offX + (rw - w) / 2, y: offY + (rh - h) / 2, w, h };
}

function drawDirectionArrow(ctx, pts, dir, color) {
  if (!dir || dir === "all" || pts.length < 3) return;
  const vecMap = {
    up: [0, -1],
    down: [0, 1],
    left: [-1, 0],
    right: [1, 0],
    "up-right": [0.7071, -0.7071],
    "up-left": [-0.7071, -0.7071],
    "down-left": [-0.7071, 0.7071],
    "down-right": [0.7071, 0.7071],
  };
  const v = vecMap[dir];
  if (!v) return;
  let cx = 0;
  let cy = 0;
  for (const [x, y] of pts) {
    cx += x;
    cy += y;
  }
  cx /= pts.length;
  cy /= pts.length;
  const len = 24;
  const x1 = cx - v[0] * len * 0.5;
  const y1 = cy - v[1] * len * 0.5;
  const x2 = cx + v[0] * len * 0.5;
  const y2 = cy + v[1] * len * 0.5;
  const angle = Math.atan2(v[1], v[0]);

  ctx.save();
  ctx.strokeStyle = "#ffffff";
  ctx.fillStyle = color;
  ctx.lineWidth = 3;
  ctx.lineCap = "round";
  ctx.beginPath();
  ctx.moveTo(x1, y1);
  ctx.lineTo(x2, y2);
  ctx.stroke();

  ctx.beginPath();
  ctx.moveTo(x2, y2);
  ctx.lineTo(x2 - 9 * Math.cos(angle - Math.PI / 6), y2 - 9 * Math.sin(angle - Math.PI / 6));
  ctx.lineTo(x2 - 9 * Math.cos(angle + Math.PI / 6), y2 - 9 * Math.sin(angle + Math.PI / 6));
  ctx.closePath();
  ctx.fill();
  ctx.stroke();
  ctx.restore();
}

function drawZoneCanvas() {
  const { cssW, cssH } = fitZoneCanvas();
  const ctx = el.zoneCanvas.getContext("2d");
  if (!ctx) return;
  ctx.clearRect(0, 0, cssW, cssH);
  if (!zoneDraw.active) return;
  const box = videoContentBox();

  zoneDraw.zones.forEach((z, zi) => {
    const isSel = zi === zoneDraw.selIdx;
    const pts = z.points.map(([nx, ny]) => [box.x + nx * box.w, box.y + ny * box.h]);
    if (pts.length >= 2) {
      ctx.beginPath();
      ctx.moveTo(pts[0][0], pts[0][1]);
      for (let i = 1; i < pts.length; i++) ctx.lineTo(pts[i][0], pts[i][1]);
      if (pts.length >= 3) {
        ctx.closePath();
        ctx.fillStyle = z.color + (isSel ? "44" : "22");
        ctx.fill();
      }
      ctx.lineWidth = isSel ? 2.5 : 1.5;
      ctx.strokeStyle = z.color;
      ctx.stroke();
    }
    drawDirectionArrow(ctx, pts, z.direction, z.color);
    if (isSel) {
      pts.forEach(([px, py]) => {
        ctx.beginPath();
        ctx.arc(px, py, 6, 0, Math.PI * 2);
        ctx.fillStyle = "#ffffff";
        ctx.fill();
        ctx.lineWidth = 2;
        ctx.strokeStyle = z.color;
        ctx.stroke();
      });
    }
  });
}

function renderZoneEditorUI() {
  const cur = zoneDraw.zones[zoneDraw.selIdx];
  el.zeZoneList.innerHTML = zoneDraw.zones
    .map(
      (z, idx) => `<li class="ze-item${idx === zoneDraw.selIdx ? " is-selected" : ""}">
      <button type="button" class="ze-item-btn" data-zi="${idx}">
        <span class="ze-item-dot" style="background:${escapeHtml(z.color)}"></span>
        <span>${escapeHtml(z.name || z.id)}</span>
      </button>
      ${
        zoneDraw.zones.length > 1
          ? `<button type="button" class="ze-item-del" data-del="${idx}" aria-label="Hapus zona">&times;</button>`
          : ""
      }
    </li>`
    )
    .join("");

  el.zeZoneList.querySelectorAll("[data-zi]").forEach((b) => {
    b.addEventListener("click", () => {
      zoneDraw.selIdx = Number(b.dataset.zi);
      renderZoneEditorUI();
      drawZoneCanvas();
    });
  });
  el.zeZoneList.querySelectorAll("[data-del]").forEach((b) => {
    b.addEventListener("click", () => {
      const idx = Number(b.dataset.del);
      zoneDraw.zones.splice(idx, 1);
      zoneDraw.selIdx = Math.max(0, Math.min(zoneDraw.selIdx, zoneDraw.zones.length - 1));
      renderZoneEditorUI();
      drawZoneCanvas();
    });
  });

  if (cur) {
    el.zeNameInput.value = cur.name;
    el.zeDirSelect.value = cur.direction || "all";
    el.zeSwatches.forEach((sw) => {
      sw.classList.toggle("is-selected", sw.dataset.color === cur.color);
    });
  }
  const allValid = zoneDraw.zones.every((z) => z.points.length >= 3);
  el.saveZoneBtn.disabled = !allValid;
}

/* ==========================================================================
   Spotlight Search Palette (Ctrl+K / Cmd+K)
   ========================================================================== */
function openSpotlight() {
  el.spotlightModal.hidden = false;
  el.spotlightInput.value = "";
  spotlightIndex = 0;
  renderSpotlightResults();
  setTimeout(() => el.spotlightInput.focus(), 20);
}

function closeSpotlight() {
  el.spotlightModal.hidden = true;
}

function renderSpotlightResults() {
  const q = (el.spotlightInput.value || "").trim().toLowerCase();
  const items = [];
  for (const [id, n] of nodes.entries()) {
    const label = `${n.nama || id}`;
    if (!q || label.toLowerCase().includes(q) || id.toLowerCase().includes(q)) {
      items.push({
        title: label,
        meta: `${id} · ${n.online ? n.status : "OFFLINE"}`,
        run: () => openCounting(id),
      });
    }
  }
  const actions = [
    { title: "Kembali ke Peta Utama", meta: "Navigasi · M", run: () => backToMap() },
    { title: "Buka CCTV Operations Wall (2×2)", meta: "Navigasi · W", run: () => openWall() },
    ...(selectedId
      ? [
          {
            title: "Export Laporan Excel Simpang Ini (.xlsx)",
            meta: "Laporan Presentasi",
            run: () => {
              const q = selectedDate ? `?date=${encodeURIComponent(selectedDate)}` : "";
              window.location.href = `${API_BASE}/export-xlsx/${encodeURIComponent(selectedId)}${q}`;
            },
          },
        ]
      : []),
    {
      title: "Export Rekap Semua Simpang (CSV)",
      meta: "Laporan MKJI",
      run: () => {
        window.location.href = `${API_BASE}/export-summary-csv`;
      },
    },
    {
      title: "Unduh Rekap Bulanan Semua Simpang (CSV)",
      meta: "Laporan Bulanan",
      run: () => {
        window.location.href = `${API_BASE}/export-monthly-summary-csv`;
      },
    },
    {
      title: "Buka Notifikasi Insiden",
      meta: "Peringatan",
      run: () => {
        if (el.alertsPopover) {
          el.alertsPopover.hidden = false;
          el.btnAlerts?.setAttribute("aria-expanded", "true");
          loadAlerts();
        }
      },
    },
    {
      title: "Ubah Tema (Gelap / Terang)",
      meta: "Tampilan",
      run: () => {
        const cur = document.documentElement.getAttribute("data-theme") || "dark";
        applyTheme(cur === "dark" ? "light" : "dark");
      },
    },
    { title: "Kelola Simpang CCTV", meta: "Pengaturan", run: () => openCrudModal() },
  ];
  if (selectedId) {
    actions.unshift({
      title: "Toggle Diagnostics HUD",
      meta: "Kamera Aktif · D",
      run: () => toggleDiagnostics(),
    });
  }
  for (const a of actions) {
    if (!q || a.title.toLowerCase().includes(q) || a.meta.toLowerCase().includes(q)) {
      items.push(a);
    }
  }
  spotlightItems = items;
  if (spotlightIndex >= items.length) spotlightIndex = 0;

  el.spotlightList.innerHTML = items.length
    ? items
        .map(
          (it, i) => `<li>
        <button type="button" class="spotlight-item${i === spotlightIndex ? " is-active" : ""}" data-sp="${i}">
          <span>${escapeHtml(it.title)}</span>
          <small>${escapeHtml(it.meta)}</small>
        </button>
      </li>`
        )
        .join("")
    : `<li class="spotlight-item"><span>Tidak ada hasil cocok</span></li>`;

  el.spotlightList.querySelectorAll("[data-sp]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const item = spotlightItems[Number(btn.dataset.sp)];
      closeSpotlight();
      if (item) item.run();
    });
  });
}

/* ==========================================================================
   CRUD Modal & Map Coordinate Picker
   ========================================================================== */
async function loadRegistryNodes() {
  try {
    const res = await fetch(`${API_BASE}/nodes`, { cache: "no-store" });
    if (!res.ok) return;
    const data = await res.json();
    registryNodes = data.nodes || [];
    renderCrudNodeList();
  } catch (_) {}
}

function openCrudModal(editNodeId = null) {
  el.crudModal.hidden = false;
  loadRegistryNodes().then(() => {
    if (editNodeId) selectCrudNode(editNodeId);
    else resetCrudForm();
  });
}

function closeCrudModal() {
  el.crudModal.hidden = true;
}

function resetCrudForm() {
  crudEditingId = null;
  el.crudFormTitle.textContent = "Tambah Simpang Baru";
  el.crudModePill.textContent = "BARU";
  el.crudId.disabled = false;
  el.crudForm.reset();
  if (el.crudEnabled) el.crudEnabled.checked = true;
  el.crudStatus.textContent = "";
  renderCrudNodeList();
}

function selectCrudNode(nodeId) {
  const n = registryNodes.find((x) => x.id === nodeId);
  if (!n) return;
  crudEditingId = n.id;
  el.crudFormTitle.textContent = `Edit ${n.nama || n.id}`;
  el.crudModePill.textContent = n.id;
  el.crudNama.value = n.nama || "";
  el.crudId.value = n.id;
  el.crudId.disabled = true;
  el.crudSource.value = n.source || "";
  el.crudLat.value = n.lat ?? "";
  el.crudLng.value = n.lng ?? "";
  el.crudTruckArea.value = n.truck_min_area ?? "";
  el.crudHeightRatio.value = n.truck_min_height_ratio ?? "";
  el.crudBusArea.value = n.bus_min_area ?? "";
  el.crudBusHeightRatio.value = n.bus_min_height_ratio ?? "";
  el.crudCarArea.value = n.car_min_area ?? "";
  el.crudScaleFar.value = n.scale_far ?? "";
  el.crudScaleNear.value = n.scale_near ?? "";
  el.crudDirections.value = Array.isArray(n.allowed_directions)
    ? n.allowed_directions.join(", ")
    : "";
  if (el.crudEnabled) el.crudEnabled.checked = n.enabled !== false;
  el.crudStatus.textContent = "";
  renderCrudNodeList();
}

function renderCrudNodeList() {
  el.crudNodeList.innerHTML = registryNodes
    .map((n) => {
      const inactive = n.enabled === false;
      return `<li class="crud-node-row${crudEditingId === n.id ? " is-selected" : ""}${inactive ? " is-inactive" : ""}">
      <button type="button" class="crud-node-select" data-id="${escapeHtml(n.id)}">
        <strong>${escapeHtml(n.nama || n.id)}</strong>
        <span>${escapeHtml(n.id)}${inactive ? " · NONAKTIF" : ""}</span>
      </button>
      <div class="crud-node-actions">
        <button type="button" class="crud-node-toggle${inactive ? " is-inactive" : ""}" data-toggle="${escapeHtml(n.id)}">${inactive ? "Aktifkan" : "Nonaktif"}</button>
        <button type="button" class="crud-node-del" data-del="${escapeHtml(n.id)}">Hapus</button>
      </div>
    </li>`;
    })
    .join("");

  el.crudNodeList.querySelectorAll(".crud-node-select").forEach((b) => {
    b.addEventListener("click", () => selectCrudNode(b.dataset.id));
  });
  el.crudNodeList.querySelectorAll(".crud-node-toggle").forEach((b) => {
    b.addEventListener("click", async () => {
      const id = b.dataset.toggle;
      const res = await apiPost(`${API_BASE}/nodes/${encodeURIComponent(id)}/toggle`, {
        method: "POST",
      });
      if (res.ok) {
        const body = await res.json().catch(() => ({}));
        const nowEnabled = body.enabled !== false;
        el.crudStatus.textContent = nowEnabled
          ? `Simpang ${id} diaktifkan.`
          : `Simpang ${id} dinonaktifkan (kamera dijeda).`;
        await loadRegistryNodes();
        if (crudEditingId === id) selectCrudNode(id);
        await pollTrafficData();
      } else {
        const body = await res.json().catch(() => ({}));
        el.crudStatus.textContent = body.detail || "Gagal mengubah status simpang.";
      }
    });
  });
  el.crudNodeList.querySelectorAll(".crud-node-del").forEach((b) => {
    b.addEventListener("click", async () => {
      const id = b.dataset.del;
      if (!window.confirm(`Hapus permanen simpang ${id}?`)) return;
      const res = await apiPost(`${API_BASE}/nodes/${encodeURIComponent(id)}`, {
        method: "DELETE",
      });
      if (res.ok) {
        nodes.delete(id);
        const mk = markers.get(id);
        if (mk && map) {
          map.removeLayer(mk);
          markers.delete(id);
        }
        const wt = wallTiles.get(id);
        if (wt) {
          wt.img?.removeAttribute("src");
          wt.tile?.remove();
          wallTiles.delete(id);
        }
        if (selectedId === id) backToMap();
        renderMapPanels();
        if (crudEditingId === id) resetCrudForm();
        el.crudStatus.textContent = `Simpang ${id} berhasil dihapus permanen.`;
        await loadRegistryNodes();
        await pollTrafficData();
      } else {
        const body = await res.json().catch(() => ({}));
        el.crudStatus.textContent = body.detail || "Gagal menghapus simpang.";
      }
    });
  });
}

function enterMapPickMode() {
  mapPickActive = true;
  mapPickLatLng = null;
  el.crudModal.hidden = true;
  el.mapPickBanner.hidden = false;
  el.pickConfirmBtn.disabled = true;
  el.pickCoordReadout.textContent = "Belum dipilih";
  if (selectedId) backToMap();
}

function exitMapPickMode(applyCoords) {
  mapPickActive = false;
  el.mapPickBanner.hidden = true;
  if (mapPickMarker && map) {
    map.removeLayer(mapPickMarker);
    mapPickMarker = null;
  }
  if (applyCoords && mapPickLatLng) {
    el.crudLat.value = mapPickLatLng.lat.toFixed(6);
    el.crudLng.value = mapPickLatLng.lng.toFixed(6);
  }
  el.crudModal.hidden = false;
}

/* ==========================================================================
   Alerts, Toasts & Real-Time SSE (with automatic HTTP Polling Fallback)
   ========================================================================== */
function updateAlertBadge(count) {
  if (!el.alertBadge) return;
  const n = Number(count) || 0;
  el.alertBadge.textContent = n > 99 ? "99+" : String(n);
  el.alertBadge.hidden = n <= 0;
}

function renderAlerts() {
  if (!el.alertsList) return;
  if (alertsCache.length === 0) {
    el.alertsList.innerHTML = `<li class="alerts-empty">Belum ada insiden tercatat.</li>`;
    return;
  }
  el.alertsList.innerHTML = alertsCache
    .map(
      (a) => `<li class="alert-item sev-${escapeHtml(a.severity || "info")}${a.acknowledged ? " is-acked" : ""}">
        <div class="alert-item-top">
          <strong>${escapeHtml(a.node_name || a.node_id)}</strong>
          <span>${escapeHtml(a.timestamp_wib || "")}</span>
        </div>
        <div class="alert-item-msg">${escapeHtml(a.message || "")}</div>
      </li>`
    )
    .join("");
}

function showToast(alert) {
  if (!el.toastStack || !alert) return;
  const div = document.createElement("div");
  div.className = `toast-item sev-${alert.severity || "info"}`;
  div.innerHTML = `<strong>${escapeHtml(alert.node_name || alert.node_id)}:</strong> ${escapeHtml(alert.message || "")}`;
  el.toastStack.prepend(div);
  while (el.toastStack.children.length > 1) {
    el.toastStack.lastElementChild?.remove();
  }
  setTimeout(() => div.remove(), 3500);
}

async function loadAlerts() {
  try {
    const res = await fetch(`${API_BASE}/alerts`, { cache: "no-store" });
    if (!res.ok) return;
    const data = await res.json();
    alertsCache = data.alerts || [];
    updateAlertBadge(data.unread_count || 0);
    renderAlerts();
  } catch (_) {}
}

async function ackAlerts() {
  try {
    const res = await fetch(`${API_BASE}/alerts/ack`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: "{}",
    });
    if (!res.ok) return;
    const data = await res.json();
    alertsCache.forEach((a) => { a.acknowledged = true; });
    updateAlertBadge(data.unread_count || 0);
    renderAlerts();
  } catch (_) {}
}

async function toggleDiagnostics() {
  if (!selectedId) return;
  const res = await apiPost(`${API_BASE}/control/${encodeURIComponent(selectedId)}/diagnostics`, {
    method: "POST",
  });
  if (el.controlStatus) {
    el.controlStatus.textContent = res.ok
      ? "Diagnostics HUD diperbarui."
      : "Gagal toggle diagnostics.";
  }
}

function applyTrafficSnapshot(data) {
  if (el.connBanner) el.connBanner.hidden = true;
  const incoming = data.nodes || {};
  nodes.clear();
  for (const [id, val] of Object.entries(incoming)) {
    nodes.set(id, val);
  }
  renderMapPanels();
  if (currentView === "wall") {
    syncWallTiles();
  }
  if (selectedId && !selectedDate) {
    const cur = nodes.get(selectedId);
    if (cur) renderAnalytics(cur);
  }
  if (data.telemetry) applyTelemetry(data.telemetry);
  if (typeof data.unread_alerts === "number") updateAlertBadge(data.unread_alerts);
}

function applyTelemetry(t) {
  const shortEp = (t.engine || "idle")
    .replace("TensorrtExecutionProvider", "TensorRT FP16")
    .replace("CUDAExecutionProvider", "CUDA")
    .replace("DmlExecutionProvider", "DirectML")
    .replace("SimulatedPipeline", "Simulasi")
    .replace("CPUExecutionProvider", "CPU");
  const latTxt = t.avg_batch_ms > 0 ? `${Number(t.avg_batch_ms).toFixed(1)} ms` : "idle";
  if (el.telemetryPillText) el.telemetryPillText.textContent = `${shortEp} · ${latTxt}`;
  if (el.telEp) el.telEp.textContent = shortEp;
  if (el.telLat) el.telLat.textContent = `${latTxt} (b${t.max_batch || 1})`;
  if (el.telWorkers) el.telWorkers.textContent = String(t.active_workers ?? 0);
  if (el.telFrames) el.telFrames.textContent = fmtNum.format(t.total_frames || 0);
}

function startFallbackPolling() {
  if (fallbackPollTimer) return;
  fallbackPollTimer = setInterval(() => {
    pollTrafficData();
    pollTelemetry();
  }, 1000);
}

function stopFallbackPolling() {
  if (!fallbackPollTimer) return;
  clearInterval(fallbackPollTimer);
  fallbackPollTimer = null;
}

function connectEventStream() {
  if (typeof EventSource === "undefined") {
    startFallbackPolling();
    return;
  }
  if (sseSource) {
    sseSource.close();
    sseSource = null;
  }
  const es = new EventSource(`${API_BASE}/stream/events`);
  sseSource = es;

  es.addEventListener("snapshot", (ev) => {
    stopFallbackPolling();
    try {
      applyTrafficSnapshot(JSON.parse(ev.data));
    } catch (_) {}
  });
  es.addEventListener("alert", (ev) => {
    try {
      const alert = JSON.parse(ev.data);
      alertsCache.unshift(alert);
      if (alertsCache.length > 100) alertsCache.pop();
      updateAlertBadge(alertsCache.filter((a) => !a.acknowledged).length);
      if (el.alertsPopover && !el.alertsPopover.hidden) renderAlerts();
      if (alert.severity === "critical") showToast(alert);
    } catch (_) {}
  });
  es.onerror = () => {
    startFallbackPolling();
  };
}

async function pollTrafficData() {
  try {
    const res = await fetch(`${API_BASE}/traffic-data`, { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    applyTrafficSnapshot(await res.json());
  } catch (err) {
    if (el.connBanner) {
      el.connText.textContent = `Koneksi backend terganggu (${err.message}).`;
      el.connBanner.hidden = false;
    }
  }
}

async function pollTelemetry() {
  try {
    const res = await fetch(`${API_BASE}/system/telemetry`, { cache: "no-store" });
    if (!res.ok) return;
    applyTelemetry(await res.json());
  } catch (_) {}
}

/* ==========================================================================
   Event Wiring
   ========================================================================== */
function bindEvents() {
  el.btnViewMap?.addEventListener("click", () => backToMap());
  el.btnViewWall?.addEventListener("click", () => openWall());
  el.btnWallBack?.addEventListener("click", () => backToMap());
  el.btnExportSummaryMap?.addEventListener("click", () => {
    window.location.href = `${API_BASE}/export-summary-csv`;
  });
  el.btnExportMonthlySummaryMap?.addEventListener("click", () => {
    window.location.href = `${API_BASE}/export-monthly-summary-csv`;
  });
  el.btnExportSummaryWall?.addEventListener("click", () => {
    window.location.href = `${API_BASE}/export-summary-csv`;
  });
  el.btnExportMonthlySummaryWall?.addEventListener("click", () => {
    window.location.href = `${API_BASE}/export-monthly-summary-csv`;
  });

  el.btnAlerts?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    const opening = el.alertsPopover.hidden;
    el.alertsPopover.hidden = !opening;
    el.btnAlerts.setAttribute("aria-expanded", String(opening));
    if (opening) loadAlerts();
  });
  el.btnAlertsAck?.addEventListener("click", () => ackAlerts());

  el.btnThemeToggle?.addEventListener("click", () => {
    const cur = document.documentElement.getAttribute("data-theme") || "dark";
    applyTheme(cur === "dark" ? "light" : "dark");
  });

  el.connRetryBtn?.addEventListener("click", () => pollTrafficData());

  el.filterChips.forEach((btn) => {
    btn.addEventListener("click", () => {
      statusFilter = btn.dataset.filter || "ALL";
      el.filterChips.forEach((c) => {
        const active = c === btn;
        c.classList.toggle("is-active", active);
        c.setAttribute("aria-pressed", String(active));
      });
      positionSegmentedThumb();
      renderMapPanels();
    });
  });

  el.btnSidebarCollapse?.addEventListener("click", () => {
    el.glassSidebar.classList.add("is-collapsed");
    el.btnSidebarCollapse.setAttribute("aria-expanded", "false");
    el.btnSidebarReopen.hidden = false;
  });

  el.btnSidebarReopen?.addEventListener("click", () => {
    el.glassSidebar.classList.remove("is-collapsed");
    el.btnSidebarCollapse.setAttribute("aria-expanded", "true");
    el.btnSidebarReopen.hidden = true;
  });

  el.btnTelemetry?.addEventListener("click", (ev) => {
    ev.stopPropagation();
    const opening = el.telemetryPopover.hidden;
    el.telemetryPopover.hidden = !opening;
    el.btnTelemetry.setAttribute("aria-expanded", String(opening));
  });

  document.addEventListener("click", (ev) => {
    if (
      el.telemetryPopover &&
      !el.telemetryPopover.hidden &&
      !el.telemetryPopover.contains(ev.target) &&
      !el.btnTelemetry.contains(ev.target)
    ) {
      el.telemetryPopover.hidden = true;
      el.btnTelemetry.setAttribute("aria-expanded", "false");
    }
    if (
      el.alertsPopover &&
      !el.alertsPopover.hidden &&
      !el.alertsPopover.contains(ev.target) &&
      !el.btnAlerts.contains(ev.target)
    ) {
      el.alertsPopover.hidden = true;
      el.btnAlerts.setAttribute("aria-expanded", "false");
    }
    if (
      el.calPopover &&
      !el.calPopover.hidden &&
      !el.calPopover.contains(ev.target) &&
      !el.btnDatePicker.contains(ev.target)
    ) {
      el.calPopover.hidden = true;
      el.btnDatePicker.setAttribute("aria-expanded", "false");
    }
  });

  el.btnSpotlight?.addEventListener("click", () => openSpotlight());
  el.spotlightInput?.addEventListener("input", () => {
    spotlightIndex = 0;
    renderSpotlightResults();
  });
  el.spotlightModal?.addEventListener("click", (e) => {
    if (e.target === el.spotlightModal) closeSpotlight();
  });

  el.backBtn?.addEventListener("click", () => backToMap());

  el.resetBtn?.addEventListener("click", async () => {
    if (!selectedId) return;
    const res = await apiPost(`${API_BASE}/control/${encodeURIComponent(selectedId)}/reset`, {
      method: "POST",
    });
    el.controlStatus.textContent = res.ok ? "Counter direset." : "Gagal reset counter.";
  });

  el.toggleRecordBtn?.addEventListener("click", async () => {
    if (!selectedId) return;
    const res = await apiPost(`${API_BASE}/control/${encodeURIComponent(selectedId)}/record`, {
      method: "POST",
    });
    el.controlStatus.textContent = res.ok ? "Status rekam diperbarui." : "Gagal toggle rekam.";
  });

  el.toggleDiagBtn?.addEventListener("click", () => toggleDiagnostics());

  el.snapshotBtn?.addEventListener("click", () => {
    if (!selectedId) return;
    window.location.href = `${API_BASE}/snapshot/${encodeURIComponent(selectedId)}`;
  });

  el.drawZoneBtn?.addEventListener("click", () => {
    if (zoneDraw.active) closeZoneEditor();
    else openZoneEditor();
  });

  el.zeAddBtn?.addEventListener("click", () => {
    const idx = zoneDraw.zones.length;
    zoneDraw.zones.push({
      id: `zone_${idx + 1}`,
      name: `Zona ${idx + 1}`,
      direction: "all",
      color: ZONE_PALETTE[idx % ZONE_PALETTE.length],
      points: [],
    });
    zoneDraw.selIdx = idx;
    renderZoneEditorUI();
    drawZoneCanvas();
  });

  el.zeNameInput?.addEventListener("input", () => {
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (cur) {
      cur.name = el.zeNameInput.value;
      renderZoneEditorUI();
    }
  });

  el.zeDirSelect?.addEventListener("change", () => {
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (cur) {
      cur.direction = el.zeDirSelect.value;
      drawZoneCanvas();
    }
  });

  el.zeSwatches.forEach((btn) => {
    btn.addEventListener("click", () => {
      const cur = zoneDraw.zones[zoneDraw.selIdx];
      if (cur) {
        cur.color = btn.dataset.color;
        renderZoneEditorUI();
        drawZoneCanvas();
      }
    });
  });

  el.zeUndoBtn?.addEventListener("click", () => {
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (cur && cur.points.length > 0) {
      cur.points.pop();
      renderZoneEditorUI();
      drawZoneCanvas();
    }
  });

  el.zeRedrawBtn?.addEventListener("click", () => {
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (cur) {
      cur.points = [];
      renderZoneEditorUI();
      drawZoneCanvas();
    }
  });

  const findVertexHit = (cur, cx, cy, box) => {
    let best = -1;
    let bestD = 14;
    cur.points.forEach(([nx, ny], idx) => {
      const px = box.x + nx * box.w;
      const py = box.y + ny * box.h;
      const d = Math.hypot(px - cx, py - cy);
      if (d <= bestD) {
        bestD = d;
        best = idx;
      }
    });
    return best;
  };

  el.zoneCanvas?.addEventListener("pointerdown", (ev) => {
    if (!zoneDraw.active) return;
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (!cur) return;
    const rect = el.zoneCanvas.getBoundingClientRect();
    const cx = ev.clientX - rect.left;
    const cy = ev.clientY - rect.top;
    const box = videoContentBox();

    const hitIdx = findVertexHit(cur, cx, cy, box);
    if (hitIdx >= 0) {
      zoneDraw.dragPointIdx = hitIdx;
      el.zoneCanvas.style.cursor = "grabbing";
      try {
        el.zoneCanvas.setPointerCapture(ev.pointerId);
      } catch (_) {}
      return;
    }
    if (cx < box.x || cx > box.x + box.w || cy < box.y || cy > box.y + box.h) return;
    cur.points.push([
      Number(((cx - box.x) / box.w).toFixed(4)),
      Number(((cy - box.y) / box.h).toFixed(4)),
    ]);
    renderZoneEditorUI();
    drawZoneCanvas();
  });

  el.zoneCanvas?.addEventListener("pointermove", (ev) => {
    if (!zoneDraw.active) return;
    const cur = zoneDraw.zones[zoneDraw.selIdx];
    if (!cur) return;
    const rect = el.zoneCanvas.getBoundingClientRect();
    const cx = ev.clientX - rect.left;
    const cy = ev.clientY - rect.top;
    const box = videoContentBox();

    if (zoneDraw.dragPointIdx >= 0 && zoneDraw.dragPointIdx < cur.points.length) {
      const nx = Math.min(1, Math.max(0, (cx - box.x) / box.w));
      const ny = Math.min(1, Math.max(0, (cy - box.y) / box.h));
      cur.points[zoneDraw.dragPointIdx] = [Number(nx.toFixed(4)), Number(ny.toFixed(4))];
      drawZoneCanvas();
      return;
    }
    const hitIdx = findVertexHit(cur, cx, cy, box);
    el.zoneCanvas.style.cursor = hitIdx >= 0 ? "grab" : "crosshair";
  });

  const endDrag = (ev) => {
    if (zoneDraw.dragPointIdx < 0) return;
    zoneDraw.dragPointIdx = -1;
    el.zoneCanvas.style.cursor = "crosshair";
    try {
      el.zoneCanvas.releasePointerCapture(ev.pointerId);
    } catch (_) {}
  };
  el.zoneCanvas?.addEventListener("pointerup", endDrag);
  el.zoneCanvas?.addEventListener("pointercancel", endDrag);

  if (typeof ResizeObserver !== "undefined" && el.videoStage) {
    const ro = new ResizeObserver(() => {
      if (zoneDraw.active) {
        fitZoneCanvas();
        drawZoneCanvas();
      }
    });
    ro.observe(el.videoStage);
  }
  el.feed?.addEventListener("load", () => {
    if (zoneDraw.active) {
      fitZoneCanvas();
      drawZoneCanvas();
    }
  });

  el.saveZoneBtn?.addEventListener("click", async () => {
    if (!selectedId) return;
    const res = await apiPost(`${API_BASE}/nodes/${encodeURIComponent(selectedId)}/zones`, {
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ zones: zoneDraw.zones }),
    });
    if (res.ok) {
      el.controlStatus.textContent = "Zona berhasil disimpan dan diterapkan.";
      closeZoneEditor();
      await pollTrafficData();
    } else {
      el.controlStatus.textContent = "Gagal menyimpan zona.";
    }
  });

  el.slotDirSelect?.addEventListener("change", () => {
    selectedDirection = el.slotDirSelect.value;
    renderSlotDetail(activeAnalyticsNode() || {});
  });

  el.slotHourSelect?.addEventListener("change", () => {
    selectedHour = el.slotHourSelect.value;
    const n = activeAnalyticsNode();
    if (n) {
      renderHourlyChart(n);
      renderSlotDetail(n);
    }
  });

  el.btnDatePicker?.addEventListener("click", () => {
    const open = el.calPopover.hidden;
    el.calPopover.hidden = !open;
    el.btnDatePicker.setAttribute("aria-expanded", String(open));
    if (open) renderCalendar();
  });
  el.calPrev?.addEventListener("click", () => {
    calCursor = new Date(calCursor.getFullYear(), calCursor.getMonth() - 1, 1);
    renderCalendar();
  });
  el.calNext?.addEventListener("click", () => {
    calCursor = new Date(calCursor.getFullYear(), calCursor.getMonth() + 1, 1);
    renderCalendar();
  });
  el.calTodayBtn?.addEventListener("click", () => selectHistoryDate(null));

  el.btnExportXlsx?.addEventListener("click", () => {
    if (!selectedId) return;
    const q = selectedDate ? `?date=${encodeURIComponent(selectedDate)}` : "";
    window.location.href = `${API_BASE}/export-xlsx/${encodeURIComponent(selectedId)}${q}`;
  });
  el.btnExportCsv?.addEventListener("click", () => {
    if (!selectedId) return;
    const q = selectedDate ? `?date=${encodeURIComponent(selectedDate)}` : "";
    window.location.href = `${API_BASE}/export-csv/${encodeURIComponent(selectedId)}${q}`;
  });
  el.btnExportMonthlyCsv?.addEventListener("click", () => {
    if (!selectedId) return;
    const m = selectedDate ? selectedDate.slice(0, 7) : "";
    const q = m ? `?month=${encodeURIComponent(m)}` : "";
    window.location.href = `${API_BASE}/export-monthly-csv/${encodeURIComponent(selectedId)}${q}`;
  });

  el.btnManageNodes?.addEventListener("click", () => openCrudModal());
  el.btnAddNodeQuick?.addEventListener("click", () => openCrudModal());
  el.crudCloseBtn?.addEventListener("click", () => closeCrudModal());
  el.crudCancelBtn?.addEventListener("click", () => closeCrudModal());
  el.crudNewBtn?.addEventListener("click", () => resetCrudForm());
  el.crudPickMapBtn?.addEventListener("click", () => enterMapPickMode());
  el.pickConfirmBtn?.addEventListener("click", () => exitMapPickMode(true));
  el.pickCancelBtn?.addEventListener("click", () => exitMapPickMode(false));

  document.querySelectorAll(".field-help-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const wrap = btn.closest(".field-help");
      const open = !wrap.classList.contains("is-open");
      document.querySelectorAll(".field-help.is-open").forEach((x) => x.classList.remove("is-open"));
      wrap.classList.toggle("is-open", open);
      btn.setAttribute("aria-expanded", String(open));
    });
  });

  el.crudForm?.addEventListener("submit", async (ev) => {
    ev.preventDefault();
    const payload = {
      nama: el.crudNama.value.trim(),
      lat: Number(el.crudLat.value),
      lng: Number(el.crudLng.value),
      source: el.crudSource.value.trim(),
      enabled: el.crudEnabled ? Boolean(el.crudEnabled.checked) : true,
    };
    if (!crudEditingId && el.crudId.value.trim()) payload.id = el.crudId.value.trim();
    if (el.crudTruckArea.value) payload.truck_min_area = Number(el.crudTruckArea.value);
    if (el.crudHeightRatio.value) payload.truck_min_height_ratio = Number(el.crudHeightRatio.value);
    const optNumOrNull = (val) => (val.trim() !== "" ? Number(val) : null);
    if (crudEditingId || el.crudBusArea.value.trim() !== "") {
      payload.bus_min_area = optNumOrNull(el.crudBusArea.value);
    }
    if (crudEditingId || el.crudBusHeightRatio.value.trim() !== "") {
      payload.bus_min_height_ratio = optNumOrNull(el.crudBusHeightRatio.value);
    }
    if (crudEditingId || el.crudCarArea.value.trim() !== "") {
      payload.car_min_area = optNumOrNull(el.crudCarArea.value);
    }
    if (el.crudScaleFar.value) payload.scale_far = Number(el.crudScaleFar.value);
    if (el.crudScaleNear.value) payload.scale_near = Number(el.crudScaleNear.value);
    if (el.crudDirections.value.trim()) {
      payload.allowed_directions = el.crudDirections.value
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
    }

    const url = crudEditingId
      ? `${API_BASE}/nodes/${encodeURIComponent(crudEditingId)}`
      : `${API_BASE}/nodes`;
    const method = crudEditingId ? "PUT" : "POST";

    const res = await apiPost(url, {
      method,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(payload),
    });
    const body = await res.json().catch(() => ({}));
    if (res.ok) {
      el.crudStatus.textContent = "Tersimpan dan worker diperbarui.";
      await loadRegistryNodes();
      await pollTrafficData();
      if (!crudEditingId && body.node?.id) selectCrudNode(body.node.id);
    } else {
      el.crudStatus.textContent = body.detail || "Gagal menyimpan simpang.";
    }
  });

  window.addEventListener("keydown", (ev) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
      ev.preventDefault();
      if (el.spotlightModal.hidden) openSpotlight();
      else closeSpotlight();
      return;
    }
    if (!el.spotlightModal.hidden) {
      if (ev.key === "Escape") {
        closeSpotlight();
      } else if (ev.key === "ArrowDown") {
        ev.preventDefault();
        if (spotlightItems.length) {
          spotlightIndex = (spotlightIndex + 1) % spotlightItems.length;
          renderSpotlightResults();
        }
      } else if (ev.key === "ArrowUp") {
        ev.preventDefault();
        if (spotlightItems.length) {
          spotlightIndex = (spotlightIndex - 1 + spotlightItems.length) % spotlightItems.length;
          renderSpotlightResults();
        }
      } else if (ev.key === "Enter") {
        const item = spotlightItems[spotlightIndex];
        if (item) {
          ev.preventDefault();
          closeSpotlight();
          item.run();
        }
      }
      return;
    }
    if (ev.key === "Escape") {
      if (mapPickActive) exitMapPickMode(false);
      else if (!el.crudModal.hidden) closeCrudModal();
      else if (!el.telemetryPopover.hidden) {
        el.telemetryPopover.hidden = true;
        el.btnTelemetry.setAttribute("aria-expanded", "false");
      } else if (!el.alertsPopover.hidden) {
        el.alertsPopover.hidden = true;
        el.btnAlerts.setAttribute("aria-expanded", "false");
      } else if (!el.calPopover.hidden) {
        el.calPopover.hidden = true;
        el.btnDatePicker.setAttribute("aria-expanded", "false");
      }
      return;
    }

    // Single-key operational shortcuts (skip while typing or in modals)
    const tag = (ev.target?.tagName || "").toUpperCase();
    if (
      tag === "INPUT" ||
      tag === "TEXTAREA" ||
      tag === "SELECT" ||
      !el.crudModal.hidden ||
      mapPickActive ||
      ev.ctrlKey ||
      ev.metaKey ||
      ev.altKey
    ) {
      return;
    }
    const k = ev.key.toLowerCase();
    if (k === "w") {
      openWall();
    } else if (k === "m") {
      backToMap();
    } else if (k === "d" && selectedId) {
      toggleDiagnostics();
    } else if (/^[1-9]$/.test(k)) {
      const idx = Number(k) - 1;
      const keys = Array.from(nodes.keys());
      if (idx < keys.length) openCounting(keys[idx]);
    }
  });

  window.addEventListener("resize", () => {
    positionSegmentedThumb();
    if (zoneDraw.active) {
      fitZoneCanvas();
      drawZoneCanvas();
    }
  });
}

/* ==========================================================================
   Bootstrap
   ========================================================================== */
document.addEventListener("DOMContentLoaded", () => {
  applyTheme(localStorage.getItem("atcs_theme") || "dark");
  updateClock();
  setInterval(updateClock, 1000);
  initMap();
  bindEvents();
  positionSegmentedThumb();

  pollTrafficData();
  pollTelemetry();
  loadAlerts();
  connectEventStream();
});
