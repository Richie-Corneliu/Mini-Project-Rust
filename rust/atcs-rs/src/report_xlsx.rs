use std::collections::HashMap;

use rust_xlsxwriter::{
    Chart, ChartDataLabel, ChartFormat, ChartLegendPosition, ChartPoint, ChartSolidFill,
    ChartType, Color, Format, FormatAlign, FormatBorder, Formula, Workbook, Worksheet, XlsxError,
};

use crate::stats::{
    BucketCounts, ClassCounts, compute_peak_metrics, compute_smp, format_slot_interval,
};

const SHEET_SUMMARY: &str = "Ringkasan & Grafik";
const SHEET_DETAIL: &str = "Detail 15 Menit";
const SHEET_RAW: &str = "Data Mentah";

// Dishub institutional + vehicle class palette
const COL_NAVY_DARK: &str = "#0F294A";
const COL_NAVY_MID: &str = "#1E3A5F";
const COL_TEAL_DARK: &str = "#115E59";
const COL_INDIGO_DARK: &str = "#3730A3";
const COL_SLATE_BORDER: &str = "#CBD5E1";
const COL_GRID_BORDER: &str = "#E2E8F0";
const COL_ZEBRA_ALT: &str = "#F8FAFC";
const COL_CARD_BG: &str = "#F8FAFC";
const COL_TOTAL_BG: &str = "#E2E8F0";
const COL_SUBTOTAL_BG: &str = "#EEF2FF";
const COL_PEAK_BG: &str = "#FEF3C7";
const COL_PEAK_FG: &str = "#92400E";
const COL_MUTED_FG: &str = "#94A3B8";
const COL_TEXT_DARK: &str = "#0F172A";
const COL_TEXT_SUB: &str = "#475569";

const COL_MOTOR: &str = "#16A34A";
const COL_MOBIL: &str = "#EAB308";
const COL_BUS: &str = "#2563EB";
const COL_TRUK: &str = "#DC2626";

const DIR_PALETTE: [&str; 6] = [
    "#0EA5E9", "#10B981", "#8B5CF6", "#F59E0B", "#EC4899", "#14B8A6",
];

#[derive(Debug, Clone)]
pub struct NodeReportInput {
    pub node_id: String,
    pub node_name: String,
    pub target_date: String,
    pub motor: u64,
    pub mobil: u64,
    pub bus: u64,
    pub truk: u64,
    pub by_direction: HashMap<String, ClassCounts>,
    pub hourly_counts: HashMap<String, BucketCounts>,
    pub slot_counts: HashMap<String, BucketCounts>,
    pub session_starts: Vec<String>,
    pub zone_order: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct HourRow {
    hour: u8,
    motor: u64,
    mobil: u64,
    bus: u64,
    truk: u64,
    total: u64,
    smp: f64,
    dir_totals: Vec<u64>,
    q_totals: [u64; 4],
}

#[derive(Debug, Clone)]
struct ReconciledReport {
    directions: Vec<String>,
    hours: Vec<HourRow>,
    sum_hours_total: u64,
    sum_hours_smp: f64,
    peak_hour_idx: Option<usize>,
    peak_hour_vol: u64,
    peak_slot_key: Option<String>,
    peak_slot_label: Option<String>,
    peak_slot_vol: u64,
    phf: Option<f64>,
    dir_summary: Vec<(String, ClassCounts)>,
}

struct Palette {
    banner_title: Format,
    banner_sub: Format,
    section_title: Format,
    group_waktu: Format,
    group_ringkasan: Format,
    group_kelas: Format,
    group_arah: Format,
    group_kuartal: Format,
    col_hdr: Format,
    col_hdr_left: Format,
    col_hdr_motor: Format,
    col_hdr_mobil: Format,
    col_hdr_bus: Format,
    col_hdr_truk: Format,
    kpi_label: Format,
    kpi_val_int: Format,
    kpi_val_dec: Format,
    kpi_val_text: Format,
    kpi_sub: Format,
    cell_label_even: Format,
    cell_label_odd: Format,
    cell_label_muted: Format,
    cell_label_peak: Format,
    cell_text_even: Format,
    cell_text_odd: Format,
    cell_text_muted: Format,
    cell_text_peak: Format,
    cell_int_even: Format,
    cell_int_odd: Format,
    cell_int_muted: Format,
    cell_int_peak: Format,
    cell_int_bold_even: Format,
    cell_int_bold_odd: Format,
    cell_int_bold_muted: Format,
    cell_int_bold_peak: Format,
    cell_smp_even: Format,
    cell_smp_odd: Format,
    cell_smp_muted: Format,
    cell_smp_peak: Format,
    cell_pct_even: Format,
    cell_pct_odd: Format,
    subtotal_label: Format,
    subtotal_int: Format,
    subtotal_smp: Format,
    total_label: Format,
    total_int: Format,
    total_smp: Format,
    total_pct: Format,
    raw_hdr: Format,
    raw_text: Format,
    raw_int: Format,
    raw_smp: Format,
}

impl Palette {
    fn new() -> Self {
        let base_border = || {
            Format::new()
                .set_border(FormatBorder::Thin)
                .set_border_color(Color::RGB(color_hex(COL_GRID_BORDER)))
                .set_align(FormatAlign::VerticalCenter)
        };
        let hdr_base = |bg: &str| {
            Format::new()
                .set_bold()
                .set_font_size(10.0)
                .set_font_color(Color::White)
                .set_background_color(Color::RGB(color_hex(bg)))
                .set_align(FormatAlign::Center)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(Color::RGB(color_hex("#334155")))
        };

        let row_label = |bg: Option<&str>, fg: &str, bold: bool| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(Color::RGB(color_hex(fg)))
                .set_align(FormatAlign::Left);
            if let Some(c) = bg {
                f = f.set_background_color(Color::RGB(color_hex(c)));
            }
            if bold {
                f = f.set_bold();
            }
            f
        };
        let row_int = |bg: Option<&str>, fg: &str, bold: bool| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(Color::RGB(color_hex(fg)))
                .set_align(FormatAlign::Right)
                .set_num_format("#,##0");
            if let Some(c) = bg {
                f = f.set_background_color(Color::RGB(color_hex(c)));
            }
            if bold {
                f = f.set_bold();
            }
            f
        };
        let row_smp = |bg: Option<&str>, fg: &str, bold: bool| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(Color::RGB(color_hex(fg)))
                .set_align(FormatAlign::Right)
                .set_num_format("#,##0.0");
            if let Some(c) = bg {
                f = f.set_background_color(Color::RGB(color_hex(c)));
            }
            if bold {
                f = f.set_bold();
            }
            f
        };
        let row_pct = |bg: Option<&str>, fg: &str| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(Color::RGB(color_hex(fg)))
                .set_align(FormatAlign::Right)
                .set_num_format("0.0%");
            if let Some(c) = bg {
                f = f.set_background_color(Color::RGB(color_hex(c)));
            }
            f
        };

        let kpi_base = || {
            Format::new()
                .set_background_color(Color::RGB(color_hex(COL_CARD_BG)))
                .set_border_left(FormatBorder::Thin)
                .set_border_right(FormatBorder::Thin)
                .set_border_color(Color::RGB(color_hex(COL_SLATE_BORDER)))
                .set_align(FormatAlign::Center)
                .set_align(FormatAlign::VerticalCenter)
        };

        Self {
            banner_title: Format::new()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(Color::White)
                .set_background_color(Color::RGB(color_hex(COL_NAVY_DARK)))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_indent(1),
            banner_sub: Format::new()
                .set_font_size(9.5)
                .set_font_color(Color::RGB(color_hex("#E2E8F0")))
                .set_background_color(Color::RGB(color_hex(COL_NAVY_MID)))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_indent(1),
            section_title: Format::new()
                .set_bold()
                .set_font_size(10.5)
                .set_font_color(Color::RGB(color_hex(COL_NAVY_DARK)))
                .set_background_color(Color::RGB(color_hex("#E2E8F0")))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(Color::RGB(color_hex(COL_SLATE_BORDER)))
                .set_indent(1),
            group_waktu: hdr_base(COL_NAVY_DARK),
            group_ringkasan: hdr_base(COL_NAVY_DARK),
            group_kelas: hdr_base(COL_NAVY_MID),
            group_arah: hdr_base(COL_TEAL_DARK),
            group_kuartal: hdr_base(COL_INDIGO_DARK),
            col_hdr: hdr_base(COL_NAVY_MID).set_font_size(9.5).set_text_wrap(),
            col_hdr_left: hdr_base(COL_NAVY_MID)
                .set_font_size(9.5)
                .set_align(FormatAlign::Left)
                .set_text_wrap(),
            col_hdr_motor: hdr_base(COL_NAVY_MID)
                .set_font_size(9.5)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(Color::RGB(color_hex(COL_MOTOR))),
            col_hdr_mobil: hdr_base(COL_NAVY_MID)
                .set_font_size(9.5)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(Color::RGB(color_hex(COL_MOBIL))),
            col_hdr_bus: hdr_base(COL_NAVY_MID)
                .set_font_size(9.5)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(Color::RGB(color_hex(COL_BUS))),
            col_hdr_truk: hdr_base(COL_NAVY_MID)
                .set_font_size(9.5)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(Color::RGB(color_hex(COL_TRUK))),
            kpi_label: kpi_base()
                .set_bold()
                .set_font_size(8.5)
                .set_font_color(Color::RGB(color_hex(COL_TEXT_SUB)))
                .set_border_top(FormatBorder::Thin),
            kpi_val_int: kpi_base()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(Color::RGB(color_hex(COL_NAVY_DARK)))
                .set_num_format("#,##0"),
            kpi_val_dec: kpi_base()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(Color::RGB(color_hex(COL_NAVY_DARK)))
                .set_num_format("#,##0.0"),
            kpi_val_text: kpi_base()
                .set_bold()
                .set_font_size(12.5)
                .set_font_color(Color::RGB(color_hex(COL_NAVY_DARK))),
            kpi_sub: kpi_base()
                .set_font_size(8.5)
                .set_font_color(Color::RGB(color_hex(COL_TEXT_SUB)))
                .set_border_bottom(FormatBorder::Thin),
            cell_label_even: row_label(None, COL_TEXT_DARK, false),
            cell_label_odd: row_label(Some(COL_ZEBRA_ALT), COL_TEXT_DARK, false),
            cell_label_muted: row_label(None, COL_MUTED_FG, false),
            cell_label_peak: row_label(Some(COL_PEAK_BG), COL_PEAK_FG, true),
            cell_text_even: row_label(None, COL_TEXT_DARK, false)
                .set_align(FormatAlign::Center),
            cell_text_odd: row_label(Some(COL_ZEBRA_ALT), COL_TEXT_DARK, false)
                .set_align(FormatAlign::Center),
            cell_text_muted: row_label(None, COL_MUTED_FG, false)
                .set_align(FormatAlign::Center),
            cell_text_peak: row_label(Some(COL_PEAK_BG), COL_PEAK_FG, true)
                .set_align(FormatAlign::Center),
            cell_int_even: row_int(None, COL_TEXT_DARK, false),
            cell_int_odd: row_int(Some(COL_ZEBRA_ALT), COL_TEXT_DARK, false),
            cell_int_muted: row_int(None, COL_MUTED_FG, false),
            cell_int_peak: row_int(Some(COL_PEAK_BG), COL_PEAK_FG, true),
            cell_int_bold_even: row_int(None, COL_TEXT_DARK, true),
            cell_int_bold_odd: row_int(Some(COL_ZEBRA_ALT), COL_TEXT_DARK, true),
            cell_int_bold_muted: row_int(None, COL_MUTED_FG, true),
            cell_int_bold_peak: row_int(Some(COL_PEAK_BG), COL_PEAK_FG, true),
            cell_smp_even: row_smp(None, COL_TEXT_DARK, false),
            cell_smp_odd: row_smp(Some(COL_ZEBRA_ALT), COL_TEXT_DARK, false),
            cell_smp_muted: row_smp(None, COL_MUTED_FG, false),
            cell_smp_peak: row_smp(Some(COL_PEAK_BG), COL_PEAK_FG, true),
            cell_pct_even: row_pct(None, COL_TEXT_DARK),
            cell_pct_odd: row_pct(Some(COL_ZEBRA_ALT), COL_TEXT_DARK),
            subtotal_label: row_label(Some(COL_SUBTOTAL_BG), COL_NAVY_DARK, true),
            subtotal_int: row_int(Some(COL_SUBTOTAL_BG), COL_NAVY_DARK, true),
            subtotal_smp: row_smp(Some(COL_SUBTOTAL_BG), COL_NAVY_DARK, true),
            total_label: row_label(Some(COL_TOTAL_BG), COL_NAVY_DARK, true)
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_int: row_int(Some(COL_TOTAL_BG), COL_NAVY_DARK, true)
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_smp: row_smp(Some(COL_TOTAL_BG), COL_NAVY_DARK, true)
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_pct: row_pct(Some(COL_TOTAL_BG), COL_NAVY_DARK)
                .set_bold()
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            raw_hdr: hdr_base(COL_NAVY_DARK).set_font_size(10.0),
            raw_text: base_border()
                .set_font_size(10.0)
                .set_font_color(Color::RGB(color_hex(COL_TEXT_DARK)))
                .set_align(FormatAlign::Left),
            raw_int: row_int(None, COL_TEXT_DARK, false),
            raw_smp: row_smp(None, COL_TEXT_DARK, false),
        }
    }
}

fn color_hex(hex: &str) -> u32 {
    u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0)
}

pub fn col_letter(mut col: u16) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

pub fn format_date_id(iso_date: &str) -> String {
    let parts: Vec<&str> = iso_date.split('-').collect();
    if parts.len() == 3 {
        let month_name = match parts[1] {
            "01" => "Januari",
            "02" => "Februari",
            "03" => "Maret",
            "04" => "April",
            "05" => "Mei",
            "06" => "Juni",
            "07" => "Juli",
            "08" => "Agustus",
            "09" => "September",
            "10" => "Oktober",
            "11" => "November",
            "12" => "Desember",
            _ => return iso_date.to_string(),
        };
        let day: u32 = parts[2].parse().unwrap_or(0);
        if day > 0 {
            return format!("{day} {month_name} {}", parts[0]);
        }
    }
    iso_date.to_string()
}

fn write_merged_or_single(
    ws: &mut Worksheet,
    r1: u32,
    c1: u16,
    r2: u32,
    c2: u16,
    text: &str,
    fmt: &Format,
) -> Result<(), XlsxError> {
    if r1 == r2 && c1 == c2 {
        ws.write_string_with_format(r1, c1, text, fmt)?;
    } else {
        ws.merge_range(r1, c1, r2, c2, text, fmt)?;
    }
    Ok(())
}

fn write_merged_formula(
    ws: &mut Worksheet,
    row: u32,
    c1: u16,
    c2: u16,
    formula: Formula,
    fmt: &Format,
) -> Result<(), XlsxError> {
    if c1 == c2 {
        ws.write_formula_with_format(row, c1, formula, fmt)?;
    } else {
        ws.merge_range(row, c1, row, c2, "", fmt)?;
        ws.write_formula_with_format(row, c1, formula, fmt)?;
    }
    Ok(())
}

fn ordered_slot_dirs(bucket: &BucketCounts, directions: &[String]) -> Vec<String> {
    let mut ordered: Vec<String> = directions
        .iter()
        .filter(|d| bucket.by_direction.contains_key(*d))
        .cloned()
        .collect();
    let mut extra: Vec<String> = bucket
        .by_direction
        .keys()
        .filter(|k| !directions.contains(*k))
        .cloned()
        .collect();
    extra.sort();
    ordered.extend(extra);
    ordered
}

fn collect_directions(input: &NodeReportInput) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    for z in &input.zone_order {
        let trimmed = z.trim();
        if !trimmed.is_empty() && !dirs.iter().any(|d| d == trimmed) {
            dirs.push(trimmed.to_string());
        }
    }

    let mut extras: Vec<String> = Vec::new();
    let mut push_extra = |k: &str| {
        let trimmed = k.trim();
        if !trimmed.is_empty()
            && !dirs.iter().any(|d| d == trimmed)
            && !extras.iter().any(|d| d == trimmed)
        {
            extras.push(trimmed.to_string());
        }
    };

    for k in input.by_direction.keys() {
        push_extra(k);
    }
    for b in input.hourly_counts.values() {
        for k in b.by_direction.keys() {
            push_extra(k);
        }
    }
    for b in input.slot_counts.values() {
        for k in b.by_direction.keys() {
            push_extra(k);
        }
    }
    extras.sort();
    dirs.extend(extras);
    dirs
}

fn reconcile_report(input: &NodeReportInput) -> ReconciledReport {
    let directions = collect_directions(input);
    let mut hours = Vec::with_capacity(24);
    let mut reconciled_hourly: HashMap<String, BucketCounts> = HashMap::with_capacity(24);
    let mut dir_accum: HashMap<String, ClassCounts> = HashMap::new();

    for h in 0..24u8 {
        let hk = format!("{h:02}");
        let mut s_m = 0u64;
        let mut s_b = 0u64;
        let mut s_bu = 0u64;
        let mut s_t = 0u64;
        let mut q_totals = [0u64; 4];
        let mut slot_dir_sum: HashMap<String, ClassCounts> = HashMap::new();

        for (qi, m) in [0u8, 15, 30, 45].iter().enumerate() {
            let sk = format!("{h:02}:{m:02}");
            if let Some(bucket) = input.slot_counts.get(&sk) {
                let mut d_m = 0u64;
                let mut d_b = 0u64;
                let mut d_bu = 0u64;
                let mut d_t = 0u64;
                for (dname, dc) in &bucket.by_direction {
                    d_m += dc.motor;
                    d_b += dc.mobil;
                    d_bu += dc.bus;
                    d_t += dc.truk;
                    let entry = slot_dir_sum.entry(dname.clone()).or_default();
                    entry.motor += dc.motor;
                    entry.mobil += dc.mobil;
                    entry.bus += dc.bus;
                    entry.truk += dc.truk;
                }
                let sm = bucket.motor.max(d_m);
                let sb = bucket.mobil.max(d_b);
                let sbu = bucket.bus.max(d_bu);
                let st = bucket.truk.max(d_t);
                let stot = bucket.total.max(sm + sb + sbu + st);
                s_m += sm;
                s_b += sb;
                s_bu += sbu;
                s_t += st;
                q_totals[qi] = stot;
            }
        }

        let hb = input.hourly_counts.get(&hk);
        let motor = s_m.max(hb.map_or(0, |b| b.motor));
        let mobil = s_b.max(hb.map_or(0, |b| b.mobil));
        let bus = s_bu.max(hb.map_or(0, |b| b.bus));
        let truk = s_t.max(hb.map_or(0, |b| b.truk));

        let mut dir_totals = Vec::with_capacity(directions.len());
        let mut hour_by_dir: HashMap<String, ClassCounts> = HashMap::new();
        for d in &directions {
            let sd = slot_dir_sum.get(d).cloned().unwrap_or_default();
            let hd = hb.and_then(|b| b.by_direction.get(d)).cloned().unwrap_or_default();
            let merged = ClassCounts {
                motor: sd.motor.max(hd.motor),
                mobil: sd.mobil.max(hd.mobil),
                bus: sd.bus.max(hd.bus),
                truk: sd.truk.max(hd.truk),
            };
            dir_totals.push(merged.total());
            let acc = dir_accum.entry(d.clone()).or_default();
            acc.motor += merged.motor;
            acc.mobil += merged.mobil;
            acc.bus += merged.bus;
            acc.truk += merged.truk;
            if merged.total() > 0 {
                hour_by_dir.insert(d.clone(), merged);
            }
        }

        let total = motor + mobil + bus + truk;
        let smp = compute_smp(motor, mobil, bus, truk);

        if total > 0 {
            reconciled_hourly.insert(
                hk,
                BucketCounts {
                    motor,
                    mobil,
                    bus,
                    truk,
                    total: total.max(hb.map_or(0, |b| b.total)),
                    by_direction: hour_by_dir,
                },
            );
        }

        hours.push(HourRow {
            hour: h,
            motor,
            mobil,
            bus,
            truk,
            total,
            smp,
            dir_totals,
            q_totals,
        });
    }

    let sum_m: u64 = hours.iter().map(|r| r.motor).sum();
    let sum_b: u64 = hours.iter().map(|r| r.mobil).sum();
    let sum_bu: u64 = hours.iter().map(|r| r.bus).sum();
    let sum_t: u64 = hours.iter().map(|r| r.truk).sum();
    let sum_hours_total = sum_m + sum_b + sum_bu + sum_t;
    let sum_hours_smp = (hours.iter().map(|r| r.smp).sum::<f64>() * 10.0).round() / 10.0;
    let grand_motor = sum_m.max(input.motor);
    let grand_mobil = sum_b.max(input.mobil);
    let grand_bus = sum_bu.max(input.bus);
    let grand_truk = sum_t.max(input.truk);

    let peak = compute_peak_metrics(&input.slot_counts, &reconciled_hourly);
    let mut peak_hour_idx = None;
    let mut best_hvol = 0u64;
    for (idx, hr) in hours.iter().enumerate() {
        if hr.total > best_hvol {
            best_hvol = hr.total;
            peak_hour_idx = Some(idx);
        }
    }

    let mut best_slot_key: Option<String> = None;
    let mut best_slot_vol = 0u64;
    for h in 0..24u8 {
        for m in [0u8, 15, 30, 45] {
            let sk = format!("{h:02}:{m:02}");
            if let Some(b) = input.slot_counts.get(&sk) {
                let vol = b.total.max(b.motor + b.mobil + b.bus + b.truk);
                if vol > best_slot_vol {
                    best_slot_vol = vol;
                    best_slot_key = Some(sk);
                }
            }
        }
    }

    let dir_summary = if directions.is_empty() {
        vec![(
            "Semua Arah".to_string(),
            ClassCounts {
                motor: grand_motor,
                mobil: grand_mobil,
                bus: grand_bus,
                truk: grand_truk,
            },
        )]
    } else {
        directions
            .iter()
            .map(|d| {
                let acc = dir_accum.get(d).cloned().unwrap_or_default();
                let top = input.by_direction.get(d).cloned().unwrap_or_default();
                (
                    d.clone(),
                    ClassCounts {
                        motor: acc.motor.max(top.motor),
                        mobil: acc.mobil.max(top.mobil),
                        bus: acc.bus.max(top.bus),
                        truk: acc.truk.max(top.truk),
                    },
                )
            })
            .collect()
    };

    ReconciledReport {
        directions,
        hours,
        sum_hours_total,
        sum_hours_smp,
        peak_hour_idx,
        peak_hour_vol: best_hvol.max(peak.peak_hour_volume),
        peak_slot_key: best_slot_key,
        peak_slot_label: peak.peak_slot_label,
        peak_slot_vol: peak.peak_slot_volume,
        phf: peak.phf,
        dir_summary,
    }
}

pub fn build_node_daily_xlsx(input: &NodeReportInput) -> Result<Vec<u8>, XlsxError> {
    let report = reconcile_report(input);
    let pal = Palette::new();
    let date_id = format_date_id(&input.target_date);

    let mut wb = Workbook::new();

    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_SUMMARY)?;
        build_summary_sheet(ws, input, &report, &pal, &date_id)?;
    }
    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_DETAIL)?;
        build_detail_sheet(ws, input, &report, &pal, &date_id)?;
    }
    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_RAW)?;
        build_raw_sheet(ws, input, &report, &pal, &date_id)?;
    }

    wb.save_to_buffer()
}

fn build_summary_sheet(
    ws: &mut Worksheet,
    input: &NodeReportInput,
    report: &ReconciledReport,
    pal: &Palette,
    date_id: &str,
) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(false);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);

    let dir_count = report.directions.len() as u16;
    let q_start: u16 = 7 + dir_count;
    let table_last_col: u16 = q_start + 3;
    let banner_last_col: u16 = table_last_col.max(11);

    // Column widths
    ws.set_column_width(0, 16.5)?;
    ws.set_column_width(1, 12.0)?;
    ws.set_column_width(2, 10.5)?;
    ws.set_column_width(3, 11.0)?;
    ws.set_column_width(4, 11.0)?;
    ws.set_column_width(5, 14.5)?; // Bus + right mini-table Arah label
    ws.set_column_width(6, 11.0)?; // Truk
    for (idx, dname) in report.directions.iter().enumerate() {
        let w = (dname.chars().count() as f64 + 3.0).clamp(13.0, 24.0);
        ws.set_column_width(7 + idx as u16, w)?;
    }
    for qi in 0..4u16 {
        let col = q_start + qi;
        let base_w = if col <= 11 { 11.5 } else { 11.0 };
        ws.set_column_width(col, base_w)?;
    }
    if banner_last_col > table_last_col {
        for c in (table_last_col + 1)..=banner_last_col {
            ws.set_column_width(c, 12.0)?;
        }
    }

    // Banner (Rows 0-1)
    ws.set_row_height(0, 30.0)?;
    ws.merge_range(
        0,
        0,
        0,
        banner_last_col,
        "LAPORAN VOLUME LALU LINTAS HARIAN — SMART ATCS BANYUMAS",
        &pal.banner_title,
    )?;

    ws.set_row_height(1, 20.0)?;
    let subtitle = format!(
        "Simpang: {} ({})  |  Tanggal: {}  |  Standar: MKJI 1997 (SMP: Motor 0.25, Mobil 1.0, Bus 1.3, Truk 1.3)",
        input.node_name, input.node_id, date_id
    );
    ws.merge_range(1, 0, 1, banner_last_col, &subtitle, &pal.banner_sub)?;
    ws.set_row_height(2, 8.0)?;

    // KPI Cards (Rows 3-5)
    ws.set_row_height(3, 17.0)?;
    ws.set_row_height(4, 24.0)?;
    ws.set_row_height(5, 16.0)?;

    let peak_hour_str = report
        .peak_hour_idx
        .map(|h| format!("{h:02}:00 - {h:02}:59"))
        .unwrap_or_else(|| "-".to_string());
    let peak_hour_sub = format!("{} kend.", report.peak_hour_vol);
    let peak_slot_str = report
        .peak_slot_label
        .clone()
        .unwrap_or_else(|| "-".to_string());
    let peak_slot_sub = format!("{} kend.", report.peak_slot_vol);
    let phf_str = report
        .phf
        .map(|v| format!("{v:.2}"))
        .unwrap_or_else(|| "-".to_string());

    // Card 1: Total Kendaraan -> =B35
    ws.merge_range(3, 0, 3, 1, "TOTAL KENDARAAN", &pal.kpi_label)?;
    write_merged_formula(
        ws,
        4,
        0,
        1,
        Formula::new("=B35").set_result(report.sum_hours_total.to_string()),
        &pal.kpi_val_int,
    )?;
    ws.merge_range(5, 0, 5, 1, "kendaraan / 24 jam", &pal.kpi_sub)?;

    // Card 2: Total SMP -> =C35
    ws.merge_range(3, 2, 3, 3, "TOTAL SMP", &pal.kpi_label)?;
    write_merged_formula(
        ws,
        4,
        2,
        3,
        Formula::new("=C35").set_result(format!("{:.1}", report.sum_hours_smp)),
        &pal.kpi_val_dec,
    )?;
    ws.merge_range(5, 2, 5, 3, "Satuan Mobil Penumpang", &pal.kpi_sub)?;

    // Card 3: Jam Puncak
    ws.merge_range(3, 4, 3, 5, "JAM PUNCAK", &pal.kpi_label)?;
    ws.merge_range(4, 4, 4, 5, &peak_hour_str, &pal.kpi_val_text)?;
    ws.merge_range(5, 4, 5, 5, &peak_hour_sub, &pal.kpi_sub)?;

    // Card 4: Slot 15-Menit Puncak
    ws.merge_range(3, 6, 3, 7, "SLOT 15-MENIT PUNCAK", &pal.kpi_label)?;
    ws.merge_range(4, 6, 4, 7, &peak_slot_str, &pal.kpi_val_text)?;
    ws.merge_range(5, 6, 5, 7, &peak_slot_sub, &pal.kpi_sub)?;

    // Card 5: PHF
    ws.merge_range(3, 8, 3, 9, "PEAK HOUR FACTOR (PHF)", &pal.kpi_label)?;
    ws.merge_range(4, 8, 4, 9, &phf_str, &pal.kpi_val_text)?;
    ws.merge_range(5, 8, 5, 9, "Stabilitas arus jam puncak", &pal.kpi_sub)?;

    ws.set_row_height(6, 10.0)?;

    // Main Hourly Table Section Header (Row 7)
    ws.set_row_height(7, 22.0)?;
    ws.merge_range(
        7,
        0,
        7,
        table_last_col,
        "REKAP VOLUME PER JAM (24 JAM PENUH)",
        &pal.section_title,
    )?;

    // Super-Headers (Row 8)
    ws.set_row_height(8, 20.0)?;
    write_merged_or_single(ws, 8, 0, 8, 0, "WAKTU", &pal.group_waktu)?;
    ws.merge_range(8, 1, 8, 2, "RINGKASAN JAM", &pal.group_ringkasan)?;
    ws.merge_range(8, 3, 8, 6, "JENIS KENDARAAN", &pal.group_kelas)?;
    if dir_count > 0 {
        write_merged_or_single(
            ws,
            8,
            7,
            8,
            7 + dir_count - 1,
            "RINCIAN ARAH",
            &pal.group_arah,
        )?;
    }
    ws.merge_range(
        8,
        q_start,
        8,
        q_start + 3,
        "DETAIL PER 15 MENIT",
        &pal.group_kuartal,
    )?;

    // Column Headers (Row 9)
    ws.set_row_height(9, 24.0)?;
    ws.write_string_with_format(9, 0, "Jam (WIB)", &pal.col_hdr_left)?;
    ws.write_string_with_format(9, 1, "Total", &pal.col_hdr)?;
    ws.write_string_with_format(9, 2, "SMP", &pal.col_hdr)?;
    ws.write_string_with_format(9, 3, "Motor", &pal.col_hdr_motor)?;
    ws.write_string_with_format(9, 4, "Mobil", &pal.col_hdr_mobil)?;
    ws.write_string_with_format(9, 5, "Bus", &pal.col_hdr_bus)?;
    ws.write_string_with_format(9, 6, "Truk", &pal.col_hdr_truk)?;
    for (idx, dname) in report.directions.iter().enumerate() {
        ws.write_string_with_format(9, 7 + idx as u16, dname, &pal.col_hdr)?;
    }
    for (qi, label) in [":00 - :14", ":15 - :29", ":30 - :44", ":45 - :59"]
        .iter()
        .enumerate()
    {
        ws.write_string_with_format(9, q_start + qi as u16, *label, &pal.col_hdr)?;
    }

    // 24 Hour Rows (Rows 10..=33 -> Excel 11..=34)
    for (idx, hr) in report.hours.iter().enumerate() {
        let r = 10 + idx as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;

        let is_peak = report.peak_hour_idx == Some(idx);
        let is_zero = hr.total == 0;
        let is_odd = idx % 2 == 1;

        let (f_lbl, f_tot, f_smp, f_int) = if is_peak {
            (
                &pal.cell_label_peak,
                &pal.cell_int_bold_peak,
                &pal.cell_smp_peak,
                &pal.cell_int_peak,
            )
        } else if is_zero {
            (
                &pal.cell_label_muted,
                &pal.cell_int_bold_muted,
                &pal.cell_smp_muted,
                &pal.cell_int_muted,
            )
        } else if is_odd {
            (
                &pal.cell_label_odd,
                &pal.cell_int_bold_odd,
                &pal.cell_smp_odd,
                &pal.cell_int_odd,
            )
        } else {
            (
                &pal.cell_label_even,
                &pal.cell_int_bold_even,
                &pal.cell_smp_even,
                &pal.cell_int_even,
            )
        };

        let hour_label = format!("{:02}:00 - {:02}:59", hr.hour, hr.hour);
        ws.write_string_with_format(r, 0, &hour_label, f_lbl)?;
        ws.write_formula_with_format(
            r,
            1,
            Formula::new(format!("=SUM(D{xl}:G{xl})")).set_result(hr.total.to_string()),
            f_tot,
        )?;
        ws.write_formula_with_format(
            r,
            2,
            Formula::new(format!("=ROUND(D{xl}*0.25+E{xl}*1+F{xl}*1.3+G{xl}*1.3,1)"))
                .set_result(format!("{:.1}", hr.smp)),
            f_smp,
        )?;
        ws.write_number_with_format(r, 3, hr.motor as f64, f_int)?;
        ws.write_number_with_format(r, 4, hr.mobil as f64, f_int)?;
        ws.write_number_with_format(r, 5, hr.bus as f64, f_int)?;
        ws.write_number_with_format(r, 6, hr.truk as f64, f_int)?;
        for (di, dv) in hr.dir_totals.iter().enumerate() {
            ws.write_number_with_format(r, 7 + di as u16, *dv as f64, f_int)?;
        }
        for (qi, qv) in hr.q_totals.iter().enumerate() {
            ws.write_number_with_format(r, q_start + qi as u16, *qv as f64, f_int)?;
        }
    }

    // Row 34 (Excel 35): TOTAL 24 JAM
    let tot_row: u32 = 34;
    ws.set_row_height(tot_row, 22.0)?;
    ws.write_string_with_format(tot_row, 0, "TOTAL 24 JAM", &pal.total_label)?;
    let sum_hours_m: u64 = report.hours.iter().map(|h| h.motor).sum();
    let sum_hours_b: u64 = report.hours.iter().map(|h| h.mobil).sum();
    let sum_hours_bu: u64 = report.hours.iter().map(|h| h.bus).sum();
    let sum_hours_t: u64 = report.hours.iter().map(|h| h.truk).sum();
    let sum_hours_tot = sum_hours_m + sum_hours_b + sum_hours_bu + sum_hours_t;
    let sum_hours_smp: f64 = (report.hours.iter().map(|h| h.smp).sum::<f64>() * 10.0).round() / 10.0;

    ws.write_formula_with_format(
        tot_row,
        1,
        Formula::new("=SUM(B11:B34)").set_result(sum_hours_tot.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        tot_row,
        2,
        Formula::new("=ROUND(SUM(C11:C34),1)").set_result(format!("{sum_hours_smp:.1}")),
        &pal.total_smp,
    )?;
    ws.write_formula_with_format(
        tot_row,
        3,
        Formula::new("=SUM(D11:D34)").set_result(sum_hours_m.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        tot_row,
        4,
        Formula::new("=SUM(E11:E34)").set_result(sum_hours_b.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        tot_row,
        5,
        Formula::new("=SUM(F11:F34)").set_result(sum_hours_bu.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        tot_row,
        6,
        Formula::new("=SUM(G11:G34)").set_result(sum_hours_t.to_string()),
        &pal.total_int,
    )?;
    for di in 0..report.directions.len() {
        let col = 7 + di as u16;
        let let_c = col_letter(col);
        let dsum: u64 = report.hours.iter().map(|h| h.dir_totals[di]).sum();
        ws.write_formula_with_format(
            tot_row,
            col,
            Formula::new(format!("=SUM({let_c}11:{let_c}34)")).set_result(dsum.to_string()),
            &pal.total_int,
        )?;
    }
    for qi in 0..4usize {
        let col = q_start + qi as u16;
        let let_c = col_letter(col);
        let qsum: u64 = report.hours.iter().map(|h| h.q_totals[qi]).sum();
        ws.write_formula_with_format(
            tot_row,
            col,
            Formula::new(format!("=SUM({let_c}11:{let_c}34)")).set_result(qsum.to_string()),
            &pal.total_int,
        )?;
    }

    ws.set_row_height(35, 12.0)?;

    // Mini-Table Left (Cols 0..=3): Komposisi Jenis Kendaraan (Rows 36..=42)
    ws.set_row_height(36, 21.0)?;
    ws.merge_range(36, 0, 36, 3, "KOMPOSISI JENIS KENDARAAN", &pal.section_title)?;

    ws.set_row_height(37, 21.0)?;
    ws.write_string_with_format(37, 0, "Jenis Kendaraan", &pal.col_hdr_left)?;
    ws.write_string_with_format(37, 1, "Jumlah", &pal.col_hdr)?;
    ws.write_string_with_format(37, 2, "Proporsi", &pal.col_hdr)?;
    ws.write_string_with_format(37, 3, "Nilai SMP", &pal.col_hdr)?;

    let class_rows = [
        ("Motor", "=D35", sum_hours_m, 0.25f64),
        ("Mobil", "=E35", sum_hours_b, 1.0f64),
        ("Bus", "=F35", sum_hours_bu, 1.3f64),
        ("Truk", "=G35", sum_hours_t, 1.3f64),
    ];
    for (i, (label, ref_f, cnt, weight)) in class_rows.iter().enumerate() {
        let r = 38 + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_pct, f_smp) = if i % 2 == 1 {
            (
                &pal.cell_label_odd,
                &pal.cell_int_odd,
                &pal.cell_pct_odd,
                &pal.cell_smp_odd,
            )
        } else {
            (
                &pal.cell_label_even,
                &pal.cell_int_even,
                &pal.cell_pct_even,
                &pal.cell_smp_even,
            )
        };
        let prop = if sum_hours_tot > 0 {
            *cnt as f64 / sum_hours_tot as f64
        } else {
            0.0
        };
        let smp_val = ((*cnt as f64 * *weight) * 10.0).round() / 10.0;
        ws.write_string_with_format(r, 0, *label, f_lbl)?;
        ws.write_formula_with_format(
            r,
            1,
            Formula::new(*ref_f).set_result(cnt.to_string()),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            2,
            Formula::new(format!("=IF($B$35>0,B{xl}/$B$35,0)")).set_result(format!("{prop:.6}")),
            f_pct,
        )?;
        ws.write_formula_with_format(
            r,
            3,
            Formula::new(format!("=ROUND(B{xl}*{weight},1)")).set_result(format!("{smp_val:.1}")),
            f_smp,
        )?;
    }

    // Class summary total row (Row 42)
    ws.set_row_height(42, 21.0)?;
    ws.write_string_with_format(42, 0, "TOTAL", &pal.total_label)?;
    ws.write_formula_with_format(
        42,
        1,
        Formula::new("=SUM(B39:B42)").set_result(sum_hours_tot.to_string()),
        &pal.total_int,
    )?;
    let total_prop = if sum_hours_tot > 0 { "1.0" } else { "0.0" };
    ws.write_formula_with_format(
        42,
        2,
        Formula::new("=SUM(C39:C42)").set_result(total_prop),
        &pal.total_pct,
    )?;
    let class_smp_tot = compute_smp(sum_hours_m, sum_hours_b, sum_hours_bu, sum_hours_t);
    ws.write_formula_with_format(
        42,
        3,
        Formula::new("=ROUND(SUM(D39:D42),1)").set_result(format!("{class_smp_tot:.1}")),
        &pal.total_smp,
    )?;

    // Mini-Table Right (Cols 5..=11, F..L): Perbandingan Antar Arah
    ws.merge_range(36, 5, 36, 11, "PERBANDINGAN ANTAR ARAH", &pal.section_title)?;
    ws.write_string_with_format(37, 5, "Arah / Zona", &pal.col_hdr_left)?;
    ws.write_string_with_format(37, 6, "Motor", &pal.col_hdr_motor)?;
    ws.write_string_with_format(37, 7, "Mobil", &pal.col_hdr_mobil)?;
    ws.write_string_with_format(37, 8, "Bus", &pal.col_hdr_bus)?;
    ws.write_string_with_format(37, 9, "Truk", &pal.col_hdr_truk)?;
    ws.write_string_with_format(37, 10, "Total", &pal.col_hdr)?;
    ws.write_string_with_format(37, 11, "Proporsi", &pal.col_hdr)?;

    let dir_first_row: u32 = 38;
    let dir_last_row: u32 = dir_first_row + report.dir_summary.len() as u32 - 1;
    let dir_tot_row: u32 = dir_last_row + 1;
    let dir_first_xl = dir_first_row + 1;
    let dir_last_xl = dir_last_row + 1;
    let dir_tot_xl = dir_tot_row + 1;

    let mut dir_grand_m = 0u64;
    let mut dir_grand_b = 0u64;
    let mut dir_grand_bu = 0u64;
    let mut dir_grand_t = 0u64;
    for (_, dc) in &report.dir_summary {
        dir_grand_m += dc.motor;
        dir_grand_b += dc.mobil;
        dir_grand_bu += dc.bus;
        dir_grand_t += dc.truk;
    }
    let dir_grand_tot = dir_grand_m + dir_grand_b + dir_grand_bu + dir_grand_t;

    for (i, (dname, dc)) in report.dir_summary.iter().enumerate() {
        let r = dir_first_row + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_bold, f_pct) = if i % 2 == 1 {
            (
                &pal.cell_label_odd,
                &pal.cell_int_odd,
                &pal.cell_int_bold_odd,
                &pal.cell_pct_odd,
            )
        } else {
            (
                &pal.cell_label_even,
                &pal.cell_int_even,
                &pal.cell_int_bold_even,
                &pal.cell_pct_even,
            )
        };
        let dtot = dc.total();
        let dprop = if dir_grand_tot > 0 {
            dtot as f64 / dir_grand_tot as f64
        } else {
            0.0
        };
        ws.write_string_with_format(r, 5, dname, f_lbl)?;
        ws.write_number_with_format(r, 6, dc.motor as f64, f_int)?;
        ws.write_number_with_format(r, 7, dc.mobil as f64, f_int)?;
        ws.write_number_with_format(r, 8, dc.bus as f64, f_int)?;
        ws.write_number_with_format(r, 9, dc.truk as f64, f_int)?;
        ws.write_formula_with_format(
            r,
            10,
            Formula::new(format!("=SUM(G{xl}:J{xl})")).set_result(dtot.to_string()),
            f_bold,
        )?;
        ws.write_formula_with_format(
            r,
            11,
            Formula::new(format!("=IF($K${dir_tot_xl}>0,K{xl}/$K${dir_tot_xl},0)"))
                .set_result(format!("{dprop:.6}")),
            f_pct,
        )?;
    }

    ws.set_row_height(dir_tot_row, 21.0)?;
    ws.write_string_with_format(dir_tot_row, 5, "TOTAL", &pal.total_label)?;
    ws.write_formula_with_format(
        dir_tot_row,
        6,
        Formula::new(format!("=SUM(G{dir_first_xl}:G{dir_last_xl})"))
            .set_result(dir_grand_m.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        dir_tot_row,
        7,
        Formula::new(format!("=SUM(H{dir_first_xl}:H{dir_last_xl})"))
            .set_result(dir_grand_b.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        dir_tot_row,
        8,
        Formula::new(format!("=SUM(I{dir_first_xl}:I{dir_last_xl})"))
            .set_result(dir_grand_bu.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        dir_tot_row,
        9,
        Formula::new(format!("=SUM(J{dir_first_xl}:J{dir_last_xl})"))
            .set_result(dir_grand_t.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        dir_tot_row,
        10,
        Formula::new(format!("=SUM(K{dir_first_xl}:K{dir_last_xl})"))
            .set_result(dir_grand_tot.to_string()),
        &pal.total_int,
    )?;
    let dir_tot_prop = if dir_grand_tot > 0 { "1.0" } else { "0.0" };
    ws.write_formula_with_format(
        dir_tot_row,
        11,
        Formula::new(format!("=SUM(L{dir_first_xl}:L{dir_last_xl})")).set_result(dir_tot_prop),
        &pal.total_pct,
    )?;

    // 3 Native Excel Charts below mini-tables
    let chart1_row: u32 = 42u32.max(dir_tot_row) + 2;

    // Chart 1: Stacked Column - Tren Volume Per Jam (24 Jam)
    let mut c1 = Chart::new(ChartType::ColumnStacked);
    c1.set_width(890).set_height(340);
    c1.title().set_name("Tren Volume Lalu Lintas Per Jam (24 Jam)");
    c1.legend().set_position(ChartLegendPosition::Top);
    c1.x_axis().set_name("Jam (WIB)");
    c1.y_axis().set_name("Jumlah Kendaraan");
    for (col_idx, hex) in [
        (3u16, COL_MOTOR),
        (4u16, COL_MOBIL),
        (5u16, COL_BUS),
        (6u16, COL_TRUK),
    ] {
        c1.add_series()
            .set_name((SHEET_SUMMARY, 9, col_idx))
            .set_categories((SHEET_SUMMARY, 10, 0, 33, 0))
            .set_values((SHEET_SUMMARY, 10, col_idx, 33, col_idx))
            .set_format(
                ChartFormat::new()
                    .set_solid_fill(ChartSolidFill::new().set_color(Color::RGB(color_hex(hex)))),
            );
    }
    ws.insert_chart(chart1_row, 0, &c1)?;

    // Chart 2: Doughnut - Komposisi Jenis Kendaraan
    let chart2_row = chart1_row + 19;
    let mut c2 = Chart::new(ChartType::Doughnut);
    c2.set_width(430).set_height(300).set_hole_size(55);
    c2.title().set_name("Komposisi Jenis Kendaraan");
    c2.legend().set_position(ChartLegendPosition::Bottom);
    let c2_points = [
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(
                ChartSolidFill::new().set_color(Color::RGB(color_hex(COL_MOTOR))),
            ),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(
                ChartSolidFill::new().set_color(Color::RGB(color_hex(COL_MOBIL))),
            ),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(
                ChartSolidFill::new().set_color(Color::RGB(color_hex(COL_BUS))),
            ),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(
                ChartSolidFill::new().set_color(Color::RGB(color_hex(COL_TRUK))),
            ),
        ),
    ];
    let mut c2_dl = ChartDataLabel::new();
    c2_dl.show_percentage();
    c2.add_series()
        .set_name("Komposisi")
        .set_categories((SHEET_SUMMARY, 38, 0, 41, 0))
        .set_values((SHEET_SUMMARY, 38, 1, 41, 1))
        .set_points(&c2_points)
        .set_data_label(&c2_dl);
    ws.insert_chart(chart2_row, 0, &c2)?;

    // Chart 3: Horizontal Bar - Perbandingan Volume Antar Arah
    let mut c3 = Chart::new(ChartType::Bar);
    c3.set_width(450).set_height(300);
    c3.title().set_name("Perbandingan Volume Antar Arah");
    c3.legend().set_hidden();
    c3.x_axis().set_name("Jumlah Kendaraan");
    let c3_points: Vec<ChartPoint> = (0..report.dir_summary.len())
        .map(|i| {
            let hex = DIR_PALETTE[i % DIR_PALETTE.len()];
            ChartPoint::new().set_format(
                ChartFormat::new()
                    .set_solid_fill(ChartSolidFill::new().set_color(Color::RGB(color_hex(hex)))),
            )
        })
        .collect();
    let mut c3_dl = ChartDataLabel::new();
    c3_dl.show_value();
    c3.add_series()
        .set_name("Total Arah")
        .set_categories((SHEET_SUMMARY, dir_first_row, 5, dir_last_row, 5))
        .set_values((SHEET_SUMMARY, dir_first_row, 10, dir_last_row, 10))
        .set_points(&c3_points)
        .set_data_label(&c3_dl);
    ws.insert_chart(chart2_row, 5, &c3)?;

    Ok(())
}

fn build_detail_sheet(
    ws: &mut Worksheet,
    input: &NodeReportInput,
    report: &ReconciledReport,
    pal: &Palette,
    date_id: &str,
) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(true);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);
    ws.set_freeze_panes(3, 0)?;

    let widths = [20.0, 26.0, 22.0, 12.0, 12.0, 12.0, 12.0, 12.0, 12.0];
    for (col, w) in widths.iter().enumerate() {
        ws.set_column_width(col as u16, *w)?;
    }

    ws.set_row_height(0, 26.0)?;
    let title = format!(
        "DETAIL VOLUME PER 15 MENIT & ARAH — {} ({})",
        input.node_name, date_id
    );
    ws.merge_range(0, 0, 0, 8, &title, &pal.banner_title)?;
    ws.set_row_height(1, 6.0)?;

    ws.set_row_height(2, 22.0)?;
    let headers = [
        "Jam (WIB)",
        "Interval 15 Menit",
        "Arah",
        "Motor",
        "Mobil",
        "Bus",
        "Truk",
        "Total",
        "SMP",
    ];
    for (c, h) in headers.iter().enumerate() {
        let fmt = match c {
            0..=2 => &pal.col_hdr_left,
            3 => &pal.col_hdr_motor,
            4 => &pal.col_hdr_mobil,
            5 => &pal.col_hdr_bus,
            6 => &pal.col_hdr_truk,
            _ => &pal.col_hdr,
        };
        ws.write_string_with_format(2, c as u16, *h, fmt)?;
    }

    let mut r: u32 = 3;
    let mut tot_m = 0u64;
    let mut tot_b = 0u64;
    let mut tot_bu = 0u64;
    let mut tot_t = 0u64;

    for h in 0..24u8 {
        let hour_label = format!("{h:02}:00 - {h:02}:59");
        let hour_first_xl = r + 1;
        let mut hour_m = 0u64;
        let mut hour_b = 0u64;
        let mut hour_bu = 0u64;
        let mut hour_t = 0u64;

        for m in [0u8, 15, 30, 45] {
            let skey = format!("{h:02}:{m:02}");
            let interval_str = format_slot_interval(&skey, &input.session_starts);
            let bucket = input.slot_counts.get(&skey).cloned().unwrap_or_default();
            let is_peak_slot = report.peak_slot_key.as_deref() == Some(skey.as_str());

            if !bucket.by_direction.is_empty() {
                for dname in ordered_slot_dirs(&bucket, &report.directions) {
                    let dc = &bucket.by_direction[&dname];
                    let dtot = dc.total();
                    let dsmp = compute_smp(dc.motor, dc.mobil, dc.bus, dc.truk);
                    hour_m += dc.motor;
                    hour_b += dc.mobil;
                    hour_bu += dc.bus;
                    hour_t += dc.truk;
                    write_detail_row(
                        ws,
                        r,
                        &hour_label,
                        &interval_str,
                        &dname,
                        dc.motor,
                        dc.mobil,
                        dc.bus,
                        dc.truk,
                        dtot,
                        dsmp,
                        is_peak_slot,
                        pal,
                    )?;
                    r += 1;
                }
            } else {
                let bm = bucket.motor;
                let bb = bucket.mobil;
                let bbu = bucket.bus;
                let bt = bucket.truk;
                let btot = bucket.total.max(bm + bb + bbu + bt);
                let bsmp = compute_smp(bm, bb, bbu, bt);
                hour_m += bm;
                hour_b += bb;
                hour_bu += bbu;
                hour_t += bt;
                write_detail_row(
                    ws,
                    r,
                    &hour_label,
                    &interval_str,
                    "Semua",
                    bm,
                    bb,
                    bbu,
                    bt,
                    btot,
                    bsmp,
                    is_peak_slot,
                    pal,
                )?;
                r += 1;
            }
        }

        let hour_last_xl = r; // previous row r-1 is 1-based r
        let hour_tot = hour_m + hour_b + hour_bu + hour_t;
        let hour_smp = compute_smp(hour_m, hour_b, hour_bu, hour_t);
        tot_m += hour_m;
        tot_b += hour_b;
        tot_bu += hour_bu;
        tot_t += hour_t;

        ws.set_row_height(r, 20.0)?;
        ws.write_string_with_format(
            r,
            0,
            format!("Subtotal {h:02}:00 - {h:02}:59"),
            &pal.subtotal_label,
        )?;
        ws.write_string_with_format(r, 1, "", &pal.subtotal_label)?;
        ws.write_string_with_format(r, 2, "Subtotal", &pal.subtotal_label)?;
        ws.write_formula_with_format(
            r,
            3,
            Formula::new(format!("=SUM(D{hour_first_xl}:D{hour_last_xl})"))
                .set_result(hour_m.to_string()),
            &pal.subtotal_int,
        )?;
        ws.write_formula_with_format(
            r,
            4,
            Formula::new(format!("=SUM(E{hour_first_xl}:E{hour_last_xl})"))
                .set_result(hour_b.to_string()),
            &pal.subtotal_int,
        )?;
        ws.write_formula_with_format(
            r,
            5,
            Formula::new(format!("=SUM(F{hour_first_xl}:F{hour_last_xl})"))
                .set_result(hour_bu.to_string()),
            &pal.subtotal_int,
        )?;
        ws.write_formula_with_format(
            r,
            6,
            Formula::new(format!("=SUM(G{hour_first_xl}:G{hour_last_xl})"))
                .set_result(hour_t.to_string()),
            &pal.subtotal_int,
        )?;
        ws.write_formula_with_format(
            r,
            7,
            Formula::new(format!("=SUM(H{hour_first_xl}:H{hour_last_xl})"))
                .set_result(hour_tot.to_string()),
            &pal.subtotal_int,
        )?;
        ws.write_formula_with_format(
            r,
            8,
            Formula::new(format!("=ROUND(SUM(I{hour_first_xl}:I{hour_last_xl}),1)"))
                .set_result(format!("{hour_smp:.1}")),
            &pal.subtotal_smp,
        )?;
        r += 1;
    }

    let last_xl = r; // previous row r-1 is 1-based r
    let grand_tot = tot_m + tot_b + tot_bu + tot_t;
    let grand_smp = compute_smp(tot_m, tot_b, tot_bu, tot_t);
    ws.set_row_height(r, 22.0)?;
    ws.write_string_with_format(r, 0, "GRAND TOTAL (24 JAM)", &pal.total_label)?;
    ws.write_string_with_format(r, 1, "", &pal.total_label)?;
    ws.write_string_with_format(r, 2, "Semua", &pal.total_label)?;
    ws.write_formula_with_format(
        r,
        3,
        Formula::new(format!("=SUMIF(C4:C{last_xl},\"Subtotal\",D4:D{last_xl})"))
            .set_result(tot_m.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        r,
        4,
        Formula::new(format!("=SUMIF(C4:C{last_xl},\"Subtotal\",E4:E{last_xl})"))
            .set_result(tot_b.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        r,
        5,
        Formula::new(format!("=SUMIF(C4:C{last_xl},\"Subtotal\",F4:F{last_xl})"))
            .set_result(tot_bu.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        r,
        6,
        Formula::new(format!("=SUMIF(C4:C{last_xl},\"Subtotal\",G4:G{last_xl})"))
            .set_result(tot_t.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        r,
        7,
        Formula::new(format!("=SUMIF(C4:C{last_xl},\"Subtotal\",H4:H{last_xl})"))
            .set_result(grand_tot.to_string()),
        &pal.total_int,
    )?;
    ws.write_formula_with_format(
        r,
        8,
        Formula::new(format!(
            "=ROUND(SUMIF(C4:C{last_xl},\"Subtotal\",I4:I{last_xl}),1)"
        ))
        .set_result(format!("{grand_smp:.1}")),
        &pal.total_smp,
    )?;

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_detail_row(
    ws: &mut Worksheet,
    r: u32,
    hour_label: &str,
    interval_str: &str,
    arah: &str,
    motor: u64,
    mobil: u64,
    bus: u64,
    truk: u64,
    tot: u64,
    smp: f64,
    is_peak_slot: bool,
    pal: &Palette,
) -> Result<(), XlsxError> {
    let xl = r + 1;
    ws.set_row_height(r, 18.0)?;
    let is_zero = tot == 0;
    let is_odd = r % 2 == 1;
    let (f_lbl, f_txt, f_int, f_bold, f_smp) = if is_peak_slot && tot > 0 {
        (
            &pal.cell_label_peak,
            &pal.cell_text_peak,
            &pal.cell_int_peak,
            &pal.cell_int_bold_peak,
            &pal.cell_smp_peak,
        )
    } else if is_zero {
        (
            &pal.cell_label_muted,
            &pal.cell_text_muted,
            &pal.cell_int_muted,
            &pal.cell_int_bold_muted,
            &pal.cell_smp_muted,
        )
    } else if is_odd {
        (
            &pal.cell_label_odd,
            &pal.cell_text_odd,
            &pal.cell_int_odd,
            &pal.cell_int_bold_odd,
            &pal.cell_smp_odd,
        )
    } else {
        (
            &pal.cell_label_even,
            &pal.cell_text_even,
            &pal.cell_int_even,
            &pal.cell_int_bold_even,
            &pal.cell_smp_even,
        )
    };

    ws.write_string_with_format(r, 0, hour_label, f_txt)?;
    ws.write_string_with_format(r, 1, interval_str, f_lbl)?;
    ws.write_string_with_format(r, 2, arah, f_lbl)?;
    ws.write_number_with_format(r, 3, motor as f64, f_int)?;
    ws.write_number_with_format(r, 4, mobil as f64, f_int)?;
    ws.write_number_with_format(r, 5, bus as f64, f_int)?;
    ws.write_number_with_format(r, 6, truk as f64, f_int)?;
    ws.write_formula_with_format(
        r,
        7,
        Formula::new(format!("=SUM(D{xl}:G{xl})")).set_result(tot.to_string()),
        f_bold,
    )?;
    ws.write_formula_with_format(
        r,
        8,
        Formula::new(format!("=ROUND(D{xl}*0.25+E{xl}*1+F{xl}*1.3+G{xl}*1.3,1)"))
            .set_result(format!("{smp:.1}")),
        f_smp,
    )?;
    Ok(())
}

fn build_raw_sheet(
    ws: &mut Worksheet,
    input: &NodeReportInput,
    report: &ReconciledReport,
    pal: &Palette,
    date_id: &str,
) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(true);
    ws.set_freeze_panes(1, 0)?;

    let widths = [16.0, 24.0, 15.0, 26.0, 22.0, 11.0, 11.0, 11.0, 11.0, 11.0, 11.0];
    for (c, w) in widths.iter().enumerate() {
        ws.set_column_width(c as u16, *w)?;
    }

    ws.set_row_height(0, 22.0)?;
    let headers = [
        "Tanggal",
        "Simpang",
        "Jam",
        "Interval 15 Menit",
        "Arah",
        "Motor",
        "Mobil",
        "Bus",
        "Truk",
        "Total",
        "SMP",
    ];
    for (c, h) in headers.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, *h, &pal.raw_hdr)?;
    }

    let mut r: u32 = 1;
    for h in 0..24u8 {
        let hour_label = format!("{h:02}:00 - {h:02}:59");
        for m in [0u8, 15, 30, 45] {
            let skey = format!("{h:02}:{m:02}");
            let interval_str = format_slot_interval(&skey, &input.session_starts);
            let bucket = input.slot_counts.get(&skey).cloned().unwrap_or_default();

            if !bucket.by_direction.is_empty() {
                for dname in ordered_slot_dirs(&bucket, &report.directions) {
                    let dc = &bucket.by_direction[&dname];
                    let dtot = dc.total();
                    let dsmp = compute_smp(dc.motor, dc.mobil, dc.bus, dc.truk);
                    write_raw_row(
                        ws,
                        r,
                        date_id,
                        &input.node_name,
                        &hour_label,
                        &interval_str,
                        &dname,
                        dc.motor,
                        dc.mobil,
                        dc.bus,
                        dc.truk,
                        dtot,
                        dsmp,
                        pal,
                    )?;
                    r += 1;
                }
            } else {
                let bm = bucket.motor;
                let bb = bucket.mobil;
                let bbu = bucket.bus;
                let bt = bucket.truk;
                let btot = bucket.total.max(bm + bb + bbu + bt);
                let bsmp = compute_smp(bm, bb, bbu, bt);
                write_raw_row(
                    ws,
                    r,
                    date_id,
                    &input.node_name,
                    &hour_label,
                    &interval_str,
                    "Semua",
                    bm,
                    bb,
                    bbu,
                    bt,
                    btot,
                    bsmp,
                    pal,
                )?;
                r += 1;
            }
        }
    }

    let last_row = r.saturating_sub(1).max(1);
    ws.autofilter(0, 0, last_row, 10)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn write_raw_row(
    ws: &mut Worksheet,
    r: u32,
    date_id: &str,
    node_name: &str,
    hour_label: &str,
    interval_str: &str,
    arah: &str,
    motor: u64,
    mobil: u64,
    bus: u64,
    truk: u64,
    tot: u64,
    smp: f64,
    pal: &Palette,
) -> Result<(), XlsxError> {
    let xl = r + 1;
    ws.write_string_with_format(r, 0, date_id, &pal.raw_text)?;
    ws.write_string_with_format(r, 1, node_name, &pal.raw_text)?;
    ws.write_string_with_format(r, 2, hour_label, &pal.raw_text)?;
    ws.write_string_with_format(r, 3, interval_str, &pal.raw_text)?;
    ws.write_string_with_format(r, 4, arah, &pal.raw_text)?;
    ws.write_number_with_format(r, 5, motor as f64, &pal.raw_int)?;
    ws.write_number_with_format(r, 6, mobil as f64, &pal.raw_int)?;
    ws.write_number_with_format(r, 7, bus as f64, &pal.raw_int)?;
    ws.write_number_with_format(r, 8, truk as f64, &pal.raw_int)?;
    ws.write_formula_with_format(
        r,
        9,
        Formula::new(format!("=SUM(F{xl}:I{xl})")).set_result(tot.to_string()),
        &pal.raw_int,
    )?;
    ws.write_formula_with_format(
        r,
        10,
        Formula::new(format!("=ROUND(F{xl}*0.25+G{xl}*1+H{xl}*1.3+I{xl}*1.3,1)"))
            .set_result(format!("{smp:.1}")),
        &pal.raw_smp,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn zip_entry_names(bytes: &[u8]) -> Vec<String> {
        let mut names = Vec::new();
        let mut i = 0usize;
        while i + 30 <= bytes.len() {
            if &bytes[i..i + 4] == b"PK\x03\x04" {
                let comp_size = u32::from_le_bytes([
                    bytes[i + 18],
                    bytes[i + 19],
                    bytes[i + 20],
                    bytes[i + 21],
                ]) as usize;
                let fname_len = u16::from_le_bytes([bytes[i + 26], bytes[i + 27]]) as usize;
                let extra_len = u16::from_le_bytes([bytes[i + 28], bytes[i + 29]]) as usize;
                let fname_start = i + 30;
                let fname_end = fname_start + fname_len;
                if fname_end <= bytes.len() {
                    if let Ok(name) = std::str::from_utf8(&bytes[fname_start..fname_end]) {
                        names.push(name.to_string());
                    }
                    let next = fname_end + extra_len + comp_size;
                    if next > i {
                        i = next;
                        continue;
                    }
                }
            }
            i += 1;
        }
        names
    }

    #[test]
    fn test_build_xlsx_multidir_has_3_sheets_and_3_charts() {
        let mut by_dir = HashMap::new();
        by_dir.insert(
            "museum BRI".to_string(),
            ClassCounts {
                motor: 1876,
                mobil: 225,
                bus: 9,
                truk: 30,
            },
        );
        by_dir.insert(
            "Bundaran Stasiun".to_string(),
            ClassCounts {
                motor: 1127,
                mobil: 228,
                bus: 6,
                truk: 25,
            },
        );

        let mut slot_counts = HashMap::new();
        let mut s0745_dirs = HashMap::new();
        s0745_dirs.insert(
            "museum BRI".to_string(),
            ClassCounts {
                motor: 477,
                mobil: 39,
                bus: 2,
                truk: 6,
            },
        );
        s0745_dirs.insert(
            "Bundaran Stasiun".to_string(),
            ClassCounts {
                motor: 312,
                mobil: 45,
                bus: 1,
                truk: 3,
            },
        );
        slot_counts.insert(
            "07:45".to_string(),
            BucketCounts {
                motor: 789,
                mobil: 84,
                bus: 3,
                truk: 9,
                total: 885,
                by_direction: s0745_dirs,
            },
        );

        let mut s0800_dirs = HashMap::new();
        s0800_dirs.insert(
            "museum BRI".to_string(),
            ClassCounts {
                motor: 883,
                mobil: 110,
                bus: 4,
                truk: 14,
            },
        );
        s0800_dirs.insert(
            "Bundaran Stasiun".to_string(),
            ClassCounts {
                motor: 479,
                mobil: 109,
                bus: 3,
                truk: 14,
            },
        );
        slot_counts.insert(
            "08:00".to_string(),
            BucketCounts {
                motor: 1362,
                mobil: 219,
                bus: 7,
                truk: 28,
                total: 1616,
                by_direction: s0800_dirs,
            },
        );

        let mut s0815_dirs = HashMap::new();
        s0815_dirs.insert(
            "museum BRI".to_string(),
            ClassCounts {
                motor: 516,
                mobil: 76,
                bus: 3,
                truk: 10,
            },
        );
        s0815_dirs.insert(
            "Bundaran Stasiun".to_string(),
            ClassCounts {
                motor: 336,
                mobil: 74,
                bus: 2,
                truk: 8,
            },
        );
        slot_counts.insert(
            "08:15".to_string(),
            BucketCounts {
                motor: 852,
                mobil: 150,
                bus: 5,
                truk: 18,
                total: 1025,
                by_direction: s0815_dirs,
            },
        );

        let input = NodeReportInput {
            node_id: "node_02".to_string(),
            node_name: "Underpass".to_string(),
            target_date: "2026-12-17".to_string(),
            motor: 3003,
            mobil: 453,
            bus: 15,
            truk: 55,
            by_direction: by_dir,
            hourly_counts: HashMap::new(),
            slot_counts,
            session_starts: vec!["07:54".to_string()],
            zone_order: vec!["museum BRI".to_string(), "Bundaran Stasiun".to_string()],
        };

        let bytes = build_node_daily_xlsx(&input).expect("xlsx build");
        if let Ok(path) = std::env::var("ATCS_DUMP_XLSX") {
            let _ = std::fs::write(path, &bytes);
        }
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = zip_entry_names(&bytes);
        for required in [
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
            "xl/worksheets/sheet3.xml",
            "xl/charts/chart1.xml",
            "xl/charts/chart2.xml",
            "xl/charts/chart3.xml",
        ] {
            assert!(
                entries.iter().any(|e| e == required),
                "missing zip entry {required} in {entries:?}"
            );
        }
    }

    #[test]
    fn test_build_xlsx_single_direction_no_merge_error() {
        let mut by_dir = HashMap::new();
        by_dir.insert(
            "zone".to_string(),
            ClassCounts {
                motor: 120,
                mobil: 40,
                bus: 3,
                truk: 5,
            },
        );
        let input = NodeReportInput {
            node_id: "node_04".to_string(),
            node_name: "Simpang Sutosoman".to_string(),
            target_date: "2026-12-17".to_string(),
            motor: 120,
            mobil: 40,
            bus: 3,
            truk: 5,
            by_direction: by_dir,
            hourly_counts: HashMap::new(),
            slot_counts: HashMap::new(),
            session_starts: Vec::new(),
            zone_order: vec!["zone".to_string()],
        };
        let bytes = build_node_daily_xlsx(&input).expect("single dir xlsx");
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = zip_entry_names(&bytes);
        assert!(entries.iter().any(|e| e == "xl/charts/chart3.xml"));
    }

    #[test]
    fn test_build_xlsx_empty_zero_counts() {
        let input = NodeReportInput {
            node_id: "node_empty".to_string(),
            node_name: "Simpang Kosong".to_string(),
            target_date: "2026-12-17".to_string(),
            motor: 0,
            mobil: 0,
            bus: 0,
            truk: 0,
            by_direction: HashMap::new(),
            hourly_counts: HashMap::new(),
            slot_counts: HashMap::new(),
            session_starts: Vec::new(),
            zone_order: Vec::new(),
        };
        let bytes = build_node_daily_xlsx(&input).expect("empty xlsx");
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = zip_entry_names(&bytes);
        assert!(entries.iter().any(|e| e == "xl/worksheets/sheet3.xml"));
        assert!(entries.iter().any(|e| e == "xl/charts/chart3.xml"));
    }
}
