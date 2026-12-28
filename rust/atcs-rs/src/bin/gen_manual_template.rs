use std::path::PathBuf;

use rust_xlsxwriter::{
    Chart, ChartDataLabel, ChartFormat, ChartLegendPosition, ChartPoint, ChartSolidFill,
    ChartType, Color, ConditionalFormatFormula, DataValidation, DataValidationRule, Format,
    FormatAlign, FormatBorder, Formula, Workbook, Worksheet, XlsxError,
};

const SHEET_SUMMARY: &str = "Ringkasan & Grafik";
const SHEET_INPUT_15M: &str = "Input 15 Menit";
const SHEET_INPUT_1H: &str = "Input 1 Jam";

const COL_NAVY_DARK: &str = "#0F294A";
const COL_NAVY_MID: &str = "#1E3A5F";
const COL_TEAL_DARK: &str = "#115E59";
const COL_INDIGO_DARK: &str = "#3730A3";
const COL_SLATE_BORDER: &str = "#CBD5E1";
const COL_GRID_BORDER: &str = "#E2E8F0";
const COL_ZEBRA_ALT: &str = "#F8FAFC";
const COL_CARD_BG: &str = "#F8FAFC";
const COL_TOTAL_BG: &str = "#E2E8F0";
const COL_PEAK_BG: &str = "#FEF3C7";
const COL_PEAK_FG: &str = "#92400E";
const COL_TEXT_DARK: &str = "#0F172A";
const COL_TEXT_SUB: &str = "#475569";

// Editable input cell styling (soft sky blue so staff immediately recognize where to type)
const COL_INPUT_BG: &str = "#EFF6FF";
const COL_INPUT_BG_ALT: &str = "#E0F2FE";
const COL_INPUT_BORDER: &str = "#93C5FD";
const COL_META_BG: &str = "#DBEAFE";
const COL_META_FG: &str = "#1E3A8A";
const COL_META_BORDER: &str = "#3B82F6";

const COL_MOTOR: &str = "#16A34A";
const COL_MOBIL: &str = "#EAB308";
const COL_BUS: &str = "#2563EB";
const COL_TRUK: &str = "#DC2626";

const DIR_HDR_BG: [&str; 4] = ["#0369A1", "#0F766E", "#6D28D9", "#B45309"];
const DIR_PALETTE: [&str; 4] = ["#0EA5E9", "#10B981", "#8B5CF6", "#F59E0B"];

fn rgb(hex: &str) -> Color {
    Color::RGB(u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0))
}

fn col_letter(mut col: u16) -> String {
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

fn whole_nonneg_validation() -> Result<DataValidation, XlsxError> {
    DataValidation::new()
        .allow_whole_number(DataValidationRule::GreaterThanOrEqualTo(0))
        .set_input_title("Input Jumlah Kendaraan")?
        .set_input_message("Masukkan bilangan bulat >= 0 (kosongkan jika 0).")?
        .set_error_title("Input Tidak Valid")?
        .set_error_message("Hanya angka bilangan bulat >= 0 yang diperbolehkan.")
}

struct Styles {
    banner_title: Format,
    banner_sub: Format,
    section_title: Format,
    meta_label: Format,
    meta_input: Format,
    meta_hint: Format,
    group_navy: Format,
    group_slate: Format,
    group_teal: Format,
    group_indigo: Format,
    group_dirs: [Format; 4],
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
    kpi_val_phf: Format,
    kpi_sub: Format,
    cell_label_even: Format,
    cell_label_odd: Format,
    cell_int_even: Format,
    cell_int_odd: Format,
    cell_int_bold_even: Format,
    cell_int_bold_odd: Format,
    cell_smp_even: Format,
    cell_smp_odd: Format,
    cell_phf_even: Format,
    cell_phf_odd: Format,
    cell_pct_even: Format,
    cell_pct_odd: Format,
    input_even: Format,
    input_odd: Format,
    input_even_end: Format,
    input_odd_end: Format,
    slot_lbl_even: Format,
    slot_lbl_odd: Format,
    slot_lbl_even_end: Format,
    slot_lbl_odd_end: Format,
    slot_auto_int_even: Format,
    slot_auto_int_odd: Format,
    slot_auto_int_even_end: Format,
    slot_auto_int_odd_end: Format,
    slot_auto_smp_even: Format,
    slot_auto_smp_odd: Format,
    slot_auto_smp_even_end: Format,
    slot_auto_smp_odd_end: Format,
    total_label: Format,
    total_int: Format,
    total_smp: Format,
    total_phf: Format,
    total_pct: Format,
    peak_cf: Format,
}

impl Styles {
    fn new() -> Self {
        let base_border = || {
            Format::new()
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_GRID_BORDER))
                .set_align(FormatAlign::VerticalCenter)
        };
        let hdr_base = |bg: &str| {
            Format::new()
                .set_bold()
                .set_font_size(9.5)
                .set_font_color(Color::White)
                .set_background_color(rgb(bg))
                .set_align(FormatAlign::Center)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb("#334155"))
        };
        let kpi_base = || {
            Format::new()
                .set_background_color(rgb(COL_CARD_BG))
                .set_border_left(FormatBorder::Thin)
                .set_border_right(FormatBorder::Thin)
                .set_border_color(rgb(COL_SLATE_BORDER))
                .set_align(FormatAlign::Center)
                .set_align(FormatAlign::VerticalCenter)
        };
        let row_lbl = |bg: Option<&str>| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_TEXT_DARK))
                .set_align(FormatAlign::Left);
            if let Some(c) = bg {
                f = f.set_background_color(rgb(c));
            }
            f
        };
        let row_int = |bg: Option<&str>, bold: bool| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_TEXT_DARK))
                .set_align(FormatAlign::Right)
                .set_num_format("#,##0");
            if let Some(c) = bg {
                f = f.set_background_color(rgb(c));
            }
            if bold {
                f = f.set_bold();
            }
            f
        };
        let row_dec = |bg: Option<&str>, fmt_str: &str| {
            let mut f = base_border()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_TEXT_DARK))
                .set_align(FormatAlign::Right)
                .set_num_format(fmt_str);
            if let Some(c) = bg {
                f = f.set_background_color(rgb(c));
            }
            f
        };
        let input_cell = |bg: &str, hour_end: bool| {
            let mut f = Format::new()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_META_FG))
                .set_background_color(rgb(bg))
                .set_align(FormatAlign::Right)
                .set_align(FormatAlign::VerticalCenter)
                .set_num_format("#,##0")
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_INPUT_BORDER));
            if hour_end {
                f = f
                    .set_border_bottom(FormatBorder::Medium)
                    .set_border_bottom_color(rgb("#64748B"));
            }
            f
        };
        let slot_lbl = |bg: Option<&str>, hour_end: bool| {
            let mut f = row_lbl(bg);
            if hour_end {
                f = f
                    .set_border_bottom(FormatBorder::Medium)
                    .set_border_bottom_color(rgb("#64748B"));
            }
            f
        };
        let slot_int = |bg: Option<&str>, hour_end: bool| {
            let mut f = row_int(bg, true);
            if hour_end {
                f = f
                    .set_border_bottom(FormatBorder::Medium)
                    .set_border_bottom_color(rgb("#64748B"));
            }
            f
        };
        let slot_smp = |bg: Option<&str>, hour_end: bool| {
            let mut f = row_dec(bg, "#,##0.0");
            if hour_end {
                f = f
                    .set_border_bottom(FormatBorder::Medium)
                    .set_border_bottom_color(rgb("#64748B"));
            }
            f
        };

        Self {
            banner_title: Format::new()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(Color::White)
                .set_background_color(rgb(COL_NAVY_DARK))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_indent(1),
            banner_sub: Format::new()
                .set_font_size(9.5)
                .set_font_color(rgb("#E2E8F0"))
                .set_background_color(rgb(COL_NAVY_MID))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_indent(1),
            section_title: Format::new()
                .set_bold()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_background_color(rgb("#E2E8F0"))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_SLATE_BORDER))
                .set_indent(1),
            meta_label: Format::new()
                .set_bold()
                .set_font_size(9.5)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_background_color(rgb("#F1F5F9"))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_SLATE_BORDER))
                .set_indent(1),
            meta_input: Format::new()
                .set_bold()
                .set_font_size(10.0)
                .set_font_color(rgb(COL_META_FG))
                .set_background_color(rgb(COL_META_BG))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_META_BORDER))
                .set_indent(1),
            meta_hint: Format::new()
                .set_italic()
                .set_font_size(9.0)
                .set_font_color(rgb(COL_TEXT_SUB))
                .set_background_color(rgb("#F8FAFC"))
                .set_align(FormatAlign::Left)
                .set_align(FormatAlign::VerticalCenter)
                .set_border(FormatBorder::Thin)
                .set_border_color(rgb(COL_GRID_BORDER))
                .set_indent(1),
            group_navy: hdr_base(COL_NAVY_DARK),
            group_slate: hdr_base(COL_NAVY_MID),
            group_teal: hdr_base(COL_TEAL_DARK),
            group_indigo: hdr_base(COL_INDIGO_DARK),
            group_dirs: [
                hdr_base(DIR_HDR_BG[0]),
                hdr_base(DIR_HDR_BG[1]),
                hdr_base(DIR_HDR_BG[2]),
                hdr_base(DIR_HDR_BG[3]),
            ],
            col_hdr: hdr_base(COL_NAVY_MID).set_text_wrap(),
            col_hdr_left: hdr_base(COL_NAVY_MID)
                .set_align(FormatAlign::Left)
                .set_text_wrap(),
            col_hdr_motor: hdr_base(COL_NAVY_MID)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(rgb(COL_MOTOR)),
            col_hdr_mobil: hdr_base(COL_NAVY_MID)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(rgb(COL_MOBIL)),
            col_hdr_bus: hdr_base(COL_NAVY_MID)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(rgb(COL_BUS)),
            col_hdr_truk: hdr_base(COL_NAVY_MID)
                .set_text_wrap()
                .set_border_bottom(FormatBorder::Thick)
                .set_border_bottom_color(rgb(COL_TRUK)),
            kpi_label: kpi_base()
                .set_bold()
                .set_font_size(8.5)
                .set_font_color(rgb(COL_TEXT_SUB))
                .set_border_top(FormatBorder::Thin),
            kpi_val_int: kpi_base()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_num_format("#,##0"),
            kpi_val_dec: kpi_base()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_num_format("#,##0.0"),
            kpi_val_text: kpi_base()
                .set_bold()
                .set_font_size(12.5)
                .set_font_color(rgb(COL_NAVY_DARK)),
            kpi_val_phf: kpi_base()
                .set_bold()
                .set_font_size(14.0)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_num_format("0.00"),
            kpi_sub: kpi_base()
                .set_font_size(8.5)
                .set_font_color(rgb(COL_TEXT_SUB))
                .set_border_bottom(FormatBorder::Thin),
            cell_label_even: row_lbl(None),
            cell_label_odd: row_lbl(Some(COL_ZEBRA_ALT)),
            cell_int_even: row_int(None, false),
            cell_int_odd: row_int(Some(COL_ZEBRA_ALT), false),
            cell_int_bold_even: row_int(None, true),
            cell_int_bold_odd: row_int(Some(COL_ZEBRA_ALT), true),
            cell_smp_even: row_dec(None, "#,##0.0"),
            cell_smp_odd: row_dec(Some(COL_ZEBRA_ALT), "#,##0.0"),
            cell_phf_even: row_dec(None, "0.00"),
            cell_phf_odd: row_dec(Some(COL_ZEBRA_ALT), "0.00"),
            cell_pct_even: row_dec(None, "0.0%"),
            cell_pct_odd: row_dec(Some(COL_ZEBRA_ALT), "0.0%"),
            input_even: input_cell(COL_INPUT_BG, false),
            input_odd: input_cell(COL_INPUT_BG_ALT, false),
            input_even_end: input_cell(COL_INPUT_BG, true),
            input_odd_end: input_cell(COL_INPUT_BG_ALT, true),
            slot_lbl_even: slot_lbl(None, false),
            slot_lbl_odd: slot_lbl(Some(COL_ZEBRA_ALT), false),
            slot_lbl_even_end: slot_lbl(None, true),
            slot_lbl_odd_end: slot_lbl(Some(COL_ZEBRA_ALT), true),
            slot_auto_int_even: slot_int(None, false),
            slot_auto_int_odd: slot_int(Some(COL_ZEBRA_ALT), false),
            slot_auto_int_even_end: slot_int(None, true),
            slot_auto_int_odd_end: slot_int(Some(COL_ZEBRA_ALT), true),
            slot_auto_smp_even: slot_smp(None, false),
            slot_auto_smp_odd: slot_smp(Some(COL_ZEBRA_ALT), false),
            slot_auto_smp_even_end: slot_smp(None, true),
            slot_auto_smp_odd_end: slot_smp(Some(COL_ZEBRA_ALT), true),
            total_label: row_lbl(Some(COL_TOTAL_BG))
                .set_bold()
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_int: row_int(Some(COL_TOTAL_BG), true)
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_smp: row_dec(Some(COL_TOTAL_BG), "#,##0.0")
                .set_bold()
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_phf: row_dec(Some(COL_TOTAL_BG), "0.00")
                .set_bold()
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            total_pct: row_dec(Some(COL_TOTAL_BG), "0.0%")
                .set_bold()
                .set_font_color(rgb(COL_NAVY_DARK))
                .set_border_top(FormatBorder::Thin)
                .set_border_bottom(FormatBorder::Double),
            peak_cf: Format::new()
                .set_bold()
                .set_background_color(rgb(COL_PEAK_BG))
                .set_font_color(rgb(COL_PEAK_FG)),
        }
    }
}

fn build_summary_sheet(ws: &mut Worksheet, st: &Styles) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(false);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);

    let widths = [
        16.0, 12.0, 10.5, 10.5, 10.5, 14.5, 10.5, 13.5, 13.5, 13.5, 13.5, 10.5, 10.5, 10.5, 10.5,
        9.0,
    ];
    for (c, w) in widths.iter().enumerate() {
        ws.set_column_width(c as u16, *w)?;
    }

    // Banner (Rows 0-1)
    ws.set_row_height(0, 30.0)?;
    ws.merge_range(
        0,
        0,
        0,
        15,
        "TEMPLATE LAPORAN MANUAL COUNTING LALU LINTAS — DISHUB BANYUMAS",
        &st.banner_title,
    )?;
    ws.set_row_height(1, 20.0)?;
    ws.merge_range(
        1,
        0,
        1,
        15,
        "Isi identitas & nama arah di sel biru muda, lalu masukkan angka survei di sheet 'Input 15 Menit'. Tabel, KPI & 3 grafik otomatis terupdate. (MKJI 1997: Motor 0.25, Mobil 1.0, Bus 1.3, Truk 1.3)",
        &st.banner_sub,
    )?;
    ws.set_row_height(2, 8.0)?;

    // Row 3 (Excel 4): Editable Survey Metadata
    ws.set_row_height(3, 22.0)?;
    ws.merge_range(3, 0, 3, 1, "Nama Simpang", &st.meta_label)?;
    ws.merge_range(3, 2, 3, 4, "[Isi Nama Simpang]", &st.meta_input)?;
    ws.write_string_with_format(3, 5, "Tanggal Survei", &st.meta_label)?;
    ws.merge_range(3, 6, 3, 7, "[DD/MM/YYYY]", &st.meta_input)?;
    ws.write_string_with_format(3, 8, "Petugas", &st.meta_label)?;
    ws.merge_range(3, 9, 3, 11, "[Nama Petugas]", &st.meta_input)?;
    ws.write_string_with_format(3, 12, "Cuaca", &st.meta_label)?;
    ws.merge_range(3, 13, 3, 15, "Cerah", &st.meta_input)?;

    // Row 4 (Excel 5): Editable Generic Direction Names (C5, E5, G5, I5)
    ws.set_row_height(4, 22.0)?;
    ws.merge_range(4, 0, 4, 1, "Nama Arah (Edit)", &st.meta_label)?;
    ws.merge_range(4, 2, 4, 3, "Arah 1", &st.meta_input)?;
    ws.merge_range(4, 4, 4, 5, "Arah 2", &st.meta_input)?;
    ws.merge_range(4, 6, 4, 7, "Arah 3", &st.meta_input)?;
    ws.merge_range(4, 8, 4, 9, "Arah 4", &st.meta_input)?;
    ws.merge_range(
        4,
        10,
        4,
        15,
        "Nama arah otomatis sinkron ke seluruh tabel & grafik. Kosongkan arah tak terpakai.",
        &st.meta_hint,
    )?;

    ws.set_row_height(5, 8.0)?;

    // KPI Cards (Rows 6-8 -> Excel 7-9, 5 cards across A..P)
    ws.set_row_height(6, 17.0)?;
    ws.set_row_height(7, 24.0)?;
    ws.set_row_height(8, 16.0)?;

    // Card 1: Total Kendaraan
    ws.merge_range(6, 0, 6, 2, "TOTAL KENDARAAN", &st.kpi_label)?;
    write_merged_formula(
        ws,
        7,
        0,
        2,
        Formula::new("=B38").set_result("0"),
        &st.kpi_val_int,
    )?;
    ws.merge_range(8, 0, 8, 2, "kendaraan / 24 jam", &st.kpi_sub)?;

    // Card 2: Total SMP
    ws.merge_range(6, 3, 6, 5, "TOTAL SMP", &st.kpi_label)?;
    write_merged_formula(
        ws,
        7,
        3,
        5,
        Formula::new("=C38").set_result("0.0"),
        &st.kpi_val_dec,
    )?;
    ws.merge_range(8, 3, 8, 5, "Satuan Mobil Penumpang", &st.kpi_sub)?;

    // Card 3: Jam Puncak
    ws.merge_range(6, 6, 6, 8, "JAM PUNCAK", &st.kpi_label)?;
    write_merged_formula(
        ws,
        7,
        6,
        8,
        Formula::new("=IF(B38>0,INDEX(A14:A37,MATCH(MAX(B14:B37),B14:B37,0)),\"-\")")
            .set_result("-"),
        &st.kpi_val_text,
    )?;
    write_merged_formula(
        ws,
        8,
        6,
        8,
        Formula::new("=IF(B38>0,TEXT(MAX(B14:B37),\"#,##0\")&\" kend.\",\"0 kend.\")")
            .set_result("0 kend."),
        &st.kpi_sub,
    )?;

    // Card 4: Slot 15-Menit Puncak
    ws.merge_range(6, 9, 6, 11, "SLOT 15-MENIT PUNCAK", &st.kpi_label)?;
    write_merged_formula(
        ws,
        7,
        9,
        11,
        Formula::new(
            "=IF(MAX('Input 15 Menit'!S6:S101)>0,INDEX('Input 15 Menit'!B6:B101,MATCH(MAX('Input 15 Menit'!S6:S101),'Input 15 Menit'!S6:S101,0)),\"-\")",
        )
        .set_result("-"),
        &st.kpi_val_text,
    )?;
    write_merged_formula(
        ws,
        8,
        9,
        11,
        Formula::new(
            "=IF(MAX('Input 15 Menit'!S6:S101)>0,TEXT(MAX('Input 15 Menit'!S6:S101),\"#,##0\")&\" kend.\",\"0 kend.\")",
        )
        .set_result("0 kend."),
        &st.kpi_sub,
    )?;

    // Card 5: PHF
    ws.merge_range(6, 12, 6, 15, "PEAK HOUR FACTOR (PHF)", &st.kpi_label)?;
    write_merged_formula(
        ws,
        7,
        12,
        15,
        Formula::new("=IF(B38>0,INDEX(P14:P37,MATCH(MAX(B14:B37),B14:B37,0)),\"-\")")
            .set_result("-"),
        &st.kpi_val_phf,
    )?;
    ws.merge_range(8, 12, 8, 15, "Stabilitas arus jam puncak", &st.kpi_sub)?;

    ws.set_row_height(9, 8.0)?;

    // Section Header (Row 10 -> Excel 11)
    ws.set_row_height(10, 22.0)?;
    ws.merge_range(
        10,
        0,
        10,
        15,
        "REKAP VOLUME PER JAM (OTOMATIS DARI SHEET 'INPUT 15 MENIT' — 24 JAM PENUH)",
        &st.section_title,
    )?;

    // Grouped Super-Headers (Row 11 -> Excel 12)
    ws.set_row_height(11, 20.0)?;
    ws.write_string_with_format(11, 0, "WAKTU", &st.group_navy)?;
    ws.merge_range(11, 1, 11, 2, "RINGKASAN JAM", &st.group_navy)?;
    ws.merge_range(11, 3, 11, 6, "JENIS KENDARAAN", &st.group_slate)?;
    ws.merge_range(11, 7, 11, 10, "RINCIAN ARAH", &st.group_teal)?;
    ws.merge_range(11, 11, 11, 14, "DETAIL PER 15 MENIT", &st.group_indigo)?;
    ws.write_string_with_format(11, 15, "PHF", &st.group_navy)?;

    // Column Headers (Row 12 -> Excel 13)
    ws.set_row_height(12, 24.0)?;
    ws.write_string_with_format(12, 0, "Jam (WIB)", &st.col_hdr_left)?;
    ws.write_string_with_format(12, 1, "Total", &st.col_hdr)?;
    ws.write_string_with_format(12, 2, "SMP", &st.col_hdr)?;
    ws.write_string_with_format(12, 3, "Motor", &st.col_hdr_motor)?;
    ws.write_string_with_format(12, 4, "Mobil", &st.col_hdr_mobil)?;
    ws.write_string_with_format(12, 5, "Bus", &st.col_hdr_bus)?;
    ws.write_string_with_format(12, 6, "Truk", &st.col_hdr_truk)?;
    for (idx, (cell_ref, def_lbl)) in [
        ("=C5", "Arah 1"),
        ("=E5", "Arah 2"),
        ("=G5", "Arah 3"),
        ("=I5", "Arah 4"),
    ]
    .iter()
    .enumerate()
    {
        ws.write_formula_with_format(
            12,
            7 + idx as u16,
            Formula::new(*cell_ref).set_result(*def_lbl),
            &st.col_hdr,
        )?;
    }
    for (qi, qlbl) in [":00 - :14", ":15 - :29", ":30 - :44", ":45 - :59"]
        .iter()
        .enumerate()
    {
        ws.write_string_with_format(12, 11 + qi as u16, *qlbl, &st.col_hdr)?;
    }
    ws.write_string_with_format(12, 15, "PHF", &st.col_hdr)?;

    // 24 Hour Rows (Rows 13..=36 -> Excel 14..=37)
    for h in 0..24u32 {
        let r = 13 + h;
        let xl = r + 1;
        let s1 = 6 + 4 * h; // first 15m slot Excel row on 'Input 15 Menit'
        let s4 = s1 + 3;
        ws.set_row_height(r, 19.0)?;

        let is_odd = h % 2 == 1;
        let (f_lbl, f_tot, f_smp, f_int, f_phf) = if is_odd {
            (
                &st.cell_label_odd,
                &st.cell_int_bold_odd,
                &st.cell_smp_odd,
                &st.cell_int_odd,
                &st.cell_phf_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.cell_int_bold_even,
                &st.cell_smp_even,
                &st.cell_int_even,
                &st.cell_phf_even,
            )
        };

        ws.write_string_with_format(r, 0, format!("{h:02}:00 - {h:02}:59"), f_lbl)?;
        ws.write_formula_with_format(
            r,
            1,
            Formula::new(format!("=SUM(D{xl}:G{xl})")).set_result("0"),
            f_tot,
        )?;
        ws.write_formula_with_format(
            r,
            2,
            Formula::new(format!("=ROUND(D{xl}*0.25+E{xl}*1+F{xl}*1.3+G{xl}*1.3,1)"))
                .set_result("0.0"),
            f_smp,
        )?;
        ws.write_formula_with_format(
            r,
            3,
            Formula::new(format!(
                "=SUM('Input 15 Menit'!C{s1}:C{s4},'Input 15 Menit'!G{s1}:G{s4},'Input 15 Menit'!K{s1}:K{s4},'Input 15 Menit'!O{s1}:O{s4})"
            ))
            .set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            4,
            Formula::new(format!(
                "=SUM('Input 15 Menit'!D{s1}:D{s4},'Input 15 Menit'!H{s1}:H{s4},'Input 15 Menit'!L{s1}:L{s4},'Input 15 Menit'!P{s1}:P{s4})"
            ))
            .set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            5,
            Formula::new(format!(
                "=SUM('Input 15 Menit'!E{s1}:E{s4},'Input 15 Menit'!I{s1}:I{s4},'Input 15 Menit'!M{s1}:M{s4},'Input 15 Menit'!Q{s1}:Q{s4})"
            ))
            .set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            6,
            Formula::new(format!(
                "=SUM('Input 15 Menit'!F{s1}:F{s4},'Input 15 Menit'!J{s1}:J{s4},'Input 15 Menit'!N{s1}:N{s4},'Input 15 Menit'!R{s1}:R{s4})"
            ))
            .set_result("0"),
            f_int,
        )?;
        // Per-direction hourly sums
        for (di, (c_start, c_end)) in [("C", "F"), ("G", "J"), ("K", "N"), ("O", "R")]
            .iter()
            .enumerate()
        {
            ws.write_formula_with_format(
                r,
                7 + di as u16,
                Formula::new(format!(
                    "=SUM('Input 15 Menit'!{c_start}{s1}:{c_end}{s4})"
                ))
                .set_result("0"),
                f_int,
            )?;
        }
        // 4 quarter totals
        for qi in 0..4u32 {
            let slot_xl = s1 + qi;
            ws.write_formula_with_format(
                r,
                11 + qi as u16,
                Formula::new(format!("='Input 15 Menit'!S{slot_xl}")).set_result("0"),
                f_int,
            )?;
        }
        // Hourly PHF
        ws.write_formula_with_format(
            r,
            15,
            Formula::new(format!(
                "=IF(MAX(L{xl}:O{xl})>0,ROUND(MIN(1,B{xl}/(4*MAX(L{xl}:O{xl}))),2),0)"
            ))
            .set_result("0.00"),
            f_phf,
        )?;
    }

    // Dynamic Peak Hour Highlight via Excel Conditional Formatting
    let peak_rule = ConditionalFormatFormula::new()
        .set_rule("=AND($B14>0,$B14=MAX($B$14:$B$37))")
        .set_format(&st.peak_cf);
    ws.add_conditional_format(13, 0, 36, 15, &peak_rule)?;

    // Row 37 (Excel 38): TOTAL 24 JAM
    ws.set_row_height(37, 22.0)?;
    ws.write_string_with_format(37, 0, "TOTAL 24 JAM", &st.total_label)?;
    ws.write_formula_with_format(
        37,
        1,
        Formula::new("=SUM(B14:B37)").set_result("0"),
        &st.total_int,
    )?;
    ws.write_formula_with_format(
        37,
        2,
        Formula::new("=ROUND(SUM(C14:C37),1)").set_result("0.0"),
        &st.total_smp,
    )?;
    for c in 3..=14u16 {
        let let_c = col_letter(c);
        ws.write_formula_with_format(
            37,
            c,
            Formula::new(format!("=SUM({let_c}14:{let_c}37)")).set_result("0"),
            &st.total_int,
        )?;
    }
    ws.write_formula_with_format(
        37,
        15,
        Formula::new("=IF(B38>0,INDEX(P14:P37,MATCH(MAX(B14:B37),B14:B37,0)),0)")
            .set_result("0.00"),
        &st.total_phf,
    )?;

    ws.set_row_height(38, 12.0)?;

    // Mini-Table Left (Cols 0..=3, Rows 39..=45 -> Excel 40..=46): Komposisi
    ws.set_row_height(39, 21.0)?;
    ws.merge_range(39, 0, 39, 3, "KOMPOSISI JENIS KENDARAAN", &st.section_title)?;
    ws.set_row_height(40, 21.0)?;
    ws.write_string_with_format(40, 0, "Jenis Kendaraan", &st.col_hdr_left)?;
    ws.write_string_with_format(40, 1, "Jumlah", &st.col_hdr)?;
    ws.write_string_with_format(40, 2, "Proporsi", &st.col_hdr)?;
    ws.write_string_with_format(40, 3, "Nilai SMP", &st.col_hdr)?;

    for (i, (lbl, ref_f, weight)) in [
        ("Motor", "=D38", 0.25f64),
        ("Mobil", "=E38", 1.0f64),
        ("Bus", "=F38", 1.3f64),
        ("Truk", "=G38", 1.3f64),
    ]
    .iter()
    .enumerate()
    {
        let r = 41 + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_pct, f_smp) = if i % 2 == 1 {
            (
                &st.cell_label_odd,
                &st.cell_int_odd,
                &st.cell_pct_odd,
                &st.cell_smp_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.cell_int_even,
                &st.cell_pct_even,
                &st.cell_smp_even,
            )
        };
        ws.write_string_with_format(r, 0, *lbl, f_lbl)?;
        ws.write_formula_with_format(r, 1, Formula::new(*ref_f).set_result("0"), f_int)?;
        ws.write_formula_with_format(
            r,
            2,
            Formula::new(format!("=IF($B$38>0,B{xl}/$B$38,0)")).set_result("0.0"),
            f_pct,
        )?;
        ws.write_formula_with_format(
            r,
            3,
            Formula::new(format!("=ROUND(B{xl}*{weight},1)")).set_result("0.0"),
            f_smp,
        )?;
    }

    ws.set_row_height(45, 21.0)?;
    ws.write_string_with_format(45, 0, "TOTAL", &st.total_label)?;
    ws.write_formula_with_format(
        45,
        1,
        Formula::new("=SUM(B42:B45)").set_result("0"),
        &st.total_int,
    )?;
    ws.write_formula_with_format(
        45,
        2,
        Formula::new("=SUM(C42:C45)").set_result("0.0"),
        &st.total_pct,
    )?;
    ws.write_formula_with_format(
        45,
        3,
        Formula::new("=ROUND(SUM(D42:D45),1)").set_result("0.0"),
        &st.total_smp,
    )?;

    // Mini-Table Right (Cols 5..=11, Rows 39..=45 -> Excel 40..=46): Perbandingan Antar Arah
    ws.merge_range(39, 5, 39, 11, "PERBANDINGAN ANTAR ARAH", &st.section_title)?;
    ws.write_string_with_format(40, 5, "Arah / Zona", &st.col_hdr_left)?;
    ws.write_string_with_format(40, 6, "Motor", &st.col_hdr_motor)?;
    ws.write_string_with_format(40, 7, "Mobil", &st.col_hdr_mobil)?;
    ws.write_string_with_format(40, 8, "Bus", &st.col_hdr_bus)?;
    ws.write_string_with_format(40, 9, "Truk", &st.col_hdr_truk)?;
    ws.write_string_with_format(40, 10, "Total", &st.col_hdr)?;
    ws.write_string_with_format(40, 11, "Proporsi", &st.col_hdr)?;

    let dir_specs = [
        ("=C5", "Arah 1", "C", "D", "E", "F"),
        ("=E5", "Arah 2", "G", "H", "I", "J"),
        ("=G5", "Arah 3", "K", "L", "M", "N"),
        ("=I5", "Arah 4", "O", "P", "Q", "R"),
    ];
    for (i, (name_ref, def_lbl, cm, cb, cbu, ct)) in dir_specs.iter().enumerate() {
        let r = 41 + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_bold, f_pct) = if i % 2 == 1 {
            (
                &st.cell_label_odd,
                &st.cell_int_odd,
                &st.cell_int_bold_odd,
                &st.cell_pct_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.cell_int_even,
                &st.cell_int_bold_even,
                &st.cell_pct_even,
            )
        };
        ws.write_formula_with_format(r, 5, Formula::new(*name_ref).set_result(*def_lbl), f_lbl)?;
        ws.write_formula_with_format(
            r,
            6,
            Formula::new(format!("='Input 15 Menit'!{cm}102")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            7,
            Formula::new(format!("='Input 15 Menit'!{cb}102")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            8,
            Formula::new(format!("='Input 15 Menit'!{cbu}102")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            9,
            Formula::new(format!("='Input 15 Menit'!{ct}102")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            10,
            Formula::new(format!("=SUM(G{xl}:J{xl})")).set_result("0"),
            f_bold,
        )?;
        ws.write_formula_with_format(
            r,
            11,
            Formula::new(format!("=IF($K$46>0,K{xl}/$K$46,0)")).set_result("0.0"),
            f_pct,
        )?;
    }

    ws.write_string_with_format(45, 5, "TOTAL", &st.total_label)?;
    for c in 6..=10u16 {
        let let_c = col_letter(c);
        ws.write_formula_with_format(
            45,
            c,
            Formula::new(format!("=SUM({let_c}42:{let_c}45)")).set_result("0"),
            &st.total_int,
        )?;
    }
    ws.write_formula_with_format(
        45,
        11,
        Formula::new("=SUM(L42:L45)").set_result("0.0"),
        &st.total_pct,
    )?;

    // 3 Native Excel Charts below Row 45
    insert_three_charts(
        ws,
        SHEET_SUMMARY,
        48,
        (13, 36, 0, 3, 4, 5, 6, 12),
        (41, 44, 0, 1),
        (41, 44, 5, 10),
        5,
    )?;

    Ok(())
}

fn build_input_15m_sheet(ws: &mut Worksheet, st: &Styles) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(true);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);
    ws.set_freeze_panes(5, 2)?;

    let widths = [
        15.0, 16.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0,
        9.0, 11.0, 10.5,
    ];
    for (c, w) in widths.iter().enumerate() {
        ws.set_column_width(c as u16, *w)?;
    }

    // Banner (Rows 0-1)
    ws.set_row_height(0, 28.0)?;
    ws.merge_range(
        0,
        0,
        0,
        19,
        "INPUT MANUAL COUNTING — INTERVAL 15 MENIT (24 JAM)",
        &st.banner_title,
    )?;
    ws.set_row_height(1, 20.0)?;
    ws.merge_range(
        1,
        0,
        1,
        19,
        "Isi angka kendaraan di sel biru muda (bilangan bulat >= 0). Edit nama arah di sheet 'Ringkasan & Grafik' baris 5. Total & SMP otomatis terhitung.",
        &st.banner_sub,
    )?;
    ws.set_row_height(2, 6.0)?;

    // Super-Headers (Row 3 -> Excel 4)
    ws.set_row_height(3, 21.0)?;
    ws.merge_range(3, 0, 3, 1, "WAKTU", &st.group_navy)?;
    for (idx, (cell_ref, def_lbl)) in [
        ("='Ringkasan & Grafik'!C5", "Arah 1"),
        ("='Ringkasan & Grafik'!E5", "Arah 2"),
        ("='Ringkasan & Grafik'!G5", "Arah 3"),
        ("='Ringkasan & Grafik'!I5", "Arah 4"),
    ]
    .iter()
    .enumerate()
    {
        let c1 = 2 + (idx as u16) * 4;
        write_merged_formula(
            ws,
            3,
            c1,
            c1 + 3,
            Formula::new(*cell_ref).set_result(*def_lbl),
            &st.group_dirs[idx],
        )?;
    }
    ws.merge_range(3, 18, 3, 19, "OTOMATIS", &st.group_navy)?;

    // Column Headers (Row 4 -> Excel 5)
    ws.set_row_height(4, 22.0)?;
    ws.write_string_with_format(4, 0, "Jam (WIB)", &st.col_hdr_left)?;
    ws.write_string_with_format(4, 1, "Interval 15 Menit", &st.col_hdr_left)?;
    for dir_i in 0..4u16 {
        let base = 2 + dir_i * 4;
        ws.write_string_with_format(4, base, "Motor", &st.col_hdr_motor)?;
        ws.write_string_with_format(4, base + 1, "Mobil", &st.col_hdr_mobil)?;
        ws.write_string_with_format(4, base + 2, "Bus", &st.col_hdr_bus)?;
        ws.write_string_with_format(4, base + 3, "Truk", &st.col_hdr_truk)?;
    }
    ws.write_string_with_format(4, 18, "Total Slot", &st.col_hdr)?;
    ws.write_string_with_format(4, 19, "SMP Slot", &st.col_hdr)?;

    // 96 Slots (Rows 5..=100 -> Excel 6..=101)
    for h in 0..24u32 {
        let hour_lbl = format!("{h:02}:00 - {h:02}:59");
        let odd_hour = h % 2 == 1;
        for (qi, m) in [0u32, 15, 30, 45].iter().enumerate() {
            let r = 5 + h * 4 + qi as u32;
            let xl = r + 1;
            let end_min = h * 60 + *m + 15;
            let slot_lbl = format!(
                "{h:02}:{m:02} - {:02}:{:02}",
                (end_min / 60) % 24,
                end_min % 60
            );
            let is_hour_end = qi == 3;
            ws.set_row_height(r, 18.5)?;

            let (f_lbl, f_inp, f_tot, f_smp) = match (odd_hour, is_hour_end) {
                (false, false) => (
                    &st.slot_lbl_even,
                    &st.input_even,
                    &st.slot_auto_int_even,
                    &st.slot_auto_smp_even,
                ),
                (false, true) => (
                    &st.slot_lbl_even_end,
                    &st.input_even_end,
                    &st.slot_auto_int_even_end,
                    &st.slot_auto_smp_even_end,
                ),
                (true, false) => (
                    &st.slot_lbl_odd,
                    &st.input_odd,
                    &st.slot_auto_int_odd,
                    &st.slot_auto_smp_odd,
                ),
                (true, true) => (
                    &st.slot_lbl_odd_end,
                    &st.input_odd_end,
                    &st.slot_auto_int_odd_end,
                    &st.slot_auto_smp_odd_end,
                ),
            };

            ws.write_string_with_format(r, 0, &hour_lbl, f_lbl)?;
            ws.write_string_with_format(r, 1, &slot_lbl, f_lbl)?;
            for c in 2..=17u16 {
                ws.write_blank(r, c, f_inp)?;
            }
            ws.write_formula_with_format(
                r,
                18,
                Formula::new(format!("=SUM(C{xl}:R{xl})")).set_result("0"),
                f_tot,
            )?;
            ws.write_formula_with_format(
                r,
                19,
                Formula::new(format!(
                    "=ROUND((C{xl}+G{xl}+K{xl}+O{xl})*0.25+(D{xl}+H{xl}+L{xl}+P{xl})*1+(E{xl}+I{xl}+M{xl}+Q{xl})*1.3+(F{xl}+J{xl}+N{xl}+R{xl})*1.3,1)"
                ))
                .set_result("0.0"),
                f_smp,
            )?;
        }
    }

    // Data validation on all input cells C6:R101
    let dv = whole_nonneg_validation()?;
    ws.add_data_validation(5, 2, 100, 17, &dv)?;

    // Row 101 (Excel 102): TOTAL 24 JAM
    ws.set_row_height(101, 22.0)?;
    ws.merge_range(101, 0, 101, 1, "TOTAL 24 JAM", &st.total_label)?;
    for c in 2..=18u16 {
        let let_c = col_letter(c);
        ws.write_formula_with_format(
            101,
            c,
            Formula::new(format!("=SUM({let_c}6:{let_c}101)")).set_result("0"),
            &st.total_int,
        )?;
    }
    ws.write_formula_with_format(
        101,
        19,
        Formula::new("=ROUND(SUM(T6:T101),1)").set_result("0.0"),
        &st.total_smp,
    )?;

    Ok(())
}

fn build_input_1h_sheet(ws: &mut Worksheet, st: &Styles) -> Result<(), XlsxError> {
    ws.set_screen_gridlines(false);
    ws.set_landscape();
    ws.set_print_fit_to_pages(1, 0);
    ws.set_freeze_panes(10, 1)?;

    let widths = [
        16.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0, 9.0,
        10.5, 10.5, 10.5, 10.5, 11.5, 10.5,
    ];
    for (c, w) in widths.iter().enumerate() {
        ws.set_column_width(c as u16, *w)?;
    }

    // Banner (Rows 0-1)
    ws.set_row_height(0, 28.0)?;
    ws.merge_range(
        0,
        0,
        0,
        22,
        "INPUT MANUAL COUNTING — RINGKAS PER 1 JAM (ALTERNATIF)",
        &st.banner_title,
    )?;
    ws.set_row_height(1, 20.0)?;
    ws.merge_range(
        1,
        0,
        1,
        22,
        "Gunakan sheet ini JIKA survei hanya mencatat total per 1 jam (tanpa rincian 15 menit). Isi sel biru muda; total, SMP, jam puncak & 3 grafik otomatis terhitung di sheet ini.",
        &st.banner_sub,
    )?;
    ws.set_row_height(2, 8.0)?;

    // 3 KPI Cards (Rows 3-5 -> Excel 4-6, across A..W)
    ws.set_row_height(3, 17.0)?;
    ws.set_row_height(4, 24.0)?;
    ws.set_row_height(5, 16.0)?;

    ws.merge_range(3, 0, 3, 6, "TOTAL KENDARAAN (1 JAM)", &st.kpi_label)?;
    write_merged_formula(
        ws,
        4,
        0,
        6,
        Formula::new("=V35").set_result("0"),
        &st.kpi_val_int,
    )?;
    ws.merge_range(5, 0, 5, 6, "kendaraan / 24 jam", &st.kpi_sub)?;

    ws.merge_range(3, 7, 3, 14, "TOTAL SMP (MKJI 1997)", &st.kpi_label)?;
    write_merged_formula(
        ws,
        4,
        7,
        14,
        Formula::new("=W35").set_result("0.0"),
        &st.kpi_val_dec,
    )?;
    ws.merge_range(5, 7, 5, 14, "Satuan Mobil Penumpang", &st.kpi_sub)?;

    ws.merge_range(3, 15, 3, 22, "JAM PUNCAK", &st.kpi_label)?;
    write_merged_formula(
        ws,
        4,
        15,
        22,
        Formula::new("=IF(V35>0,INDEX(A11:A34,MATCH(MAX(V11:V34),V11:V34,0)),\"-\")")
            .set_result("-"),
        &st.kpi_val_text,
    )?;
    write_merged_formula(
        ws,
        5,
        15,
        22,
        Formula::new("=IF(V35>0,TEXT(MAX(V11:V34),\"#,##0\")&\" kend.\",\"0 kend.\")")
            .set_result("0 kend."),
        &st.kpi_sub,
    )?;

    ws.set_row_height(6, 8.0)?;

    // Section Header (Row 7 -> Excel 8)
    ws.set_row_height(7, 22.0)?;
    ws.merge_range(
        7,
        0,
        7,
        22,
        "INPUT & REKAP PER 1 JAM (24 JAM PENUH)",
        &st.section_title,
    )?;

    // Super-Headers (Row 8 -> Excel 9)
    ws.set_row_height(8, 20.0)?;
    ws.write_string_with_format(8, 0, "WAKTU", &st.group_navy)?;
    for (idx, (cell_ref, def_lbl)) in [
        ("='Ringkasan & Grafik'!C5", "Arah 1"),
        ("='Ringkasan & Grafik'!E5", "Arah 2"),
        ("='Ringkasan & Grafik'!G5", "Arah 3"),
        ("='Ringkasan & Grafik'!I5", "Arah 4"),
    ]
    .iter()
    .enumerate()
    {
        let c1 = 1 + (idx as u16) * 4;
        write_merged_formula(
            ws,
            8,
            c1,
            c1 + 3,
            Formula::new(*cell_ref).set_result(*def_lbl),
            &st.group_dirs[idx],
        )?;
    }
    ws.merge_range(8, 17, 8, 22, "RINGKASAN OTOMATIS", &st.group_navy)?;

    // Column Headers (Row 9 -> Excel 10)
    ws.set_row_height(9, 23.0)?;
    ws.write_string_with_format(9, 0, "Jam (WIB)", &st.col_hdr_left)?;
    for dir_i in 0..4u16 {
        let base = 1 + dir_i * 4;
        ws.write_string_with_format(9, base, "Motor", &st.col_hdr_motor)?;
        ws.write_string_with_format(9, base + 1, "Mobil", &st.col_hdr_mobil)?;
        ws.write_string_with_format(9, base + 2, "Bus", &st.col_hdr_bus)?;
        ws.write_string_with_format(9, base + 3, "Truk", &st.col_hdr_truk)?;
    }
    ws.write_string_with_format(9, 17, "Motor", &st.col_hdr_motor)?;
    ws.write_string_with_format(9, 18, "Mobil", &st.col_hdr_mobil)?;
    ws.write_string_with_format(9, 19, "Bus", &st.col_hdr_bus)?;
    ws.write_string_with_format(9, 20, "Truk", &st.col_hdr_truk)?;
    ws.write_string_with_format(9, 21, "Total", &st.col_hdr)?;
    ws.write_string_with_format(9, 22, "SMP", &st.col_hdr)?;

    // 24 Hourly Input Rows (Rows 10..=33 -> Excel 11..=34)
    for h in 0..24u32 {
        let r = 10 + h;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let is_odd = h % 2 == 1;
        let (f_lbl, f_inp, f_int, f_bold, f_smp) = if is_odd {
            (
                &st.cell_label_odd,
                &st.input_odd,
                &st.cell_int_odd,
                &st.cell_int_bold_odd,
                &st.cell_smp_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.input_even,
                &st.cell_int_even,
                &st.cell_int_bold_even,
                &st.cell_smp_even,
            )
        };

        ws.write_string_with_format(r, 0, format!("{h:02}:00 - {h:02}:59"), f_lbl)?;
        for c in 1..=16u16 {
            ws.write_blank(r, c, f_inp)?;
        }
        ws.write_formula_with_format(
            r,
            17,
            Formula::new(format!("=B{xl}+F{xl}+J{xl}+N{xl}")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            18,
            Formula::new(format!("=C{xl}+G{xl}+K{xl}+O{xl}")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            19,
            Formula::new(format!("=D{xl}+H{xl}+L{xl}+P{xl}")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            20,
            Formula::new(format!("=E{xl}+I{xl}+M{xl}+Q{xl}")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            21,
            Formula::new(format!("=SUM(R{xl}:U{xl})")).set_result("0"),
            f_bold,
        )?;
        ws.write_formula_with_format(
            r,
            22,
            Formula::new(format!("=ROUND(R{xl}*0.25+S{xl}*1+T{xl}*1.3+U{xl}*1.3,1)"))
                .set_result("0.0"),
            f_smp,
        )?;
    }

    let dv = whole_nonneg_validation()?;
    ws.add_data_validation(10, 1, 33, 16, &dv)?;

    let peak_rule = ConditionalFormatFormula::new()
        .set_rule("=AND($V11>0,$V11=MAX($V$11:$V$34))")
        .set_format(&st.peak_cf);
    ws.add_conditional_format(10, 0, 33, 22, &peak_rule)?;

    // Row 34 (Excel 35): TOTAL 24 JAM
    ws.set_row_height(34, 22.0)?;
    ws.write_string_with_format(34, 0, "TOTAL 24 JAM", &st.total_label)?;
    for c in 1..=21u16 {
        let let_c = col_letter(c);
        ws.write_formula_with_format(
            34,
            c,
            Formula::new(format!("=SUM({let_c}11:{let_c}34)")).set_result("0"),
            &st.total_int,
        )?;
    }
    ws.write_formula_with_format(
        34,
        22,
        Formula::new("=ROUND(SUM(W11:W34),1)").set_result("0.0"),
        &st.total_smp,
    )?;

    ws.set_row_height(35, 12.0)?;

    // Mini-Table Left (Cols 0..=3, Rows 36..=42 -> Excel 37..=43): Komposisi
    ws.set_row_height(36, 21.0)?;
    ws.merge_range(36, 0, 36, 3, "KOMPOSISI JENIS KENDARAAN", &st.section_title)?;
    ws.set_row_height(37, 21.0)?;
    ws.write_string_with_format(37, 0, "Jenis Kendaraan", &st.col_hdr_left)?;
    ws.write_string_with_format(37, 1, "Jumlah", &st.col_hdr)?;
    ws.write_string_with_format(37, 2, "Proporsi", &st.col_hdr)?;
    ws.write_string_with_format(37, 3, "Nilai SMP", &st.col_hdr)?;

    for (i, (lbl, ref_f, weight)) in [
        ("Motor", "=R35", 0.25f64),
        ("Mobil", "=S35", 1.0f64),
        ("Bus", "=T35", 1.3f64),
        ("Truk", "=U35", 1.3f64),
    ]
    .iter()
    .enumerate()
    {
        let r = 38 + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_pct, f_smp) = if i % 2 == 1 {
            (
                &st.cell_label_odd,
                &st.cell_int_odd,
                &st.cell_pct_odd,
                &st.cell_smp_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.cell_int_even,
                &st.cell_pct_even,
                &st.cell_smp_even,
            )
        };
        ws.write_string_with_format(r, 0, *lbl, f_lbl)?;
        ws.write_formula_with_format(r, 1, Formula::new(*ref_f).set_result("0"), f_int)?;
        ws.write_formula_with_format(
            r,
            2,
            Formula::new(format!("=IF($V$35>0,B{xl}/$V$35,0)")).set_result("0.0"),
            f_pct,
        )?;
        ws.write_formula_with_format(
            r,
            3,
            Formula::new(format!("=ROUND(B{xl}*{weight},1)")).set_result("0.0"),
            f_smp,
        )?;
    }

    ws.set_row_height(42, 21.0)?;
    ws.write_string_with_format(42, 0, "TOTAL", &st.total_label)?;
    ws.write_formula_with_format(
        42,
        1,
        Formula::new("=SUM(B39:B42)").set_result("0"),
        &st.total_int,
    )?;
    ws.write_formula_with_format(
        42,
        2,
        Formula::new("=SUM(C39:C42)").set_result("0.0"),
        &st.total_pct,
    )?;
    ws.write_formula_with_format(
        42,
        3,
        Formula::new("=ROUND(SUM(D39:D42),1)").set_result("0.0"),
        &st.total_smp,
    )?;

    // Mini-Table Right (Cols 5..=11, Rows 36..=42 -> Excel 37..=43): Perbandingan Arah
    ws.merge_range(36, 5, 36, 11, "PERBANDINGAN ANTAR ARAH", &st.section_title)?;
    ws.write_string_with_format(37, 5, "Arah / Zona", &st.col_hdr_left)?;
    ws.write_string_with_format(37, 6, "Motor", &st.col_hdr_motor)?;
    ws.write_string_with_format(37, 7, "Mobil", &st.col_hdr_mobil)?;
    ws.write_string_with_format(37, 8, "Bus", &st.col_hdr_bus)?;
    ws.write_string_with_format(37, 9, "Truk", &st.col_hdr_truk)?;
    ws.write_string_with_format(37, 10, "Total", &st.col_hdr)?;
    ws.write_string_with_format(37, 11, "Proporsi", &st.col_hdr)?;

    let dir_specs = [
        ("='Ringkasan & Grafik'!C5", "Arah 1", "B", "C", "D", "E"),
        ("='Ringkasan & Grafik'!E5", "Arah 2", "F", "G", "H", "I"),
        ("='Ringkasan & Grafik'!G5", "Arah 3", "J", "K", "L", "M"),
        ("='Ringkasan & Grafik'!I5", "Arah 4", "N", "O", "P", "Q"),
    ];
    for (i, (name_ref, def_lbl, cm, cb, cbu, ct)) in dir_specs.iter().enumerate() {
        let r = 38 + i as u32;
        let xl = r + 1;
        ws.set_row_height(r, 19.0)?;
        let (f_lbl, f_int, f_bold, f_pct) = if i % 2 == 1 {
            (
                &st.cell_label_odd,
                &st.cell_int_odd,
                &st.cell_int_bold_odd,
                &st.cell_pct_odd,
            )
        } else {
            (
                &st.cell_label_even,
                &st.cell_int_even,
                &st.cell_int_bold_even,
                &st.cell_pct_even,
            )
        };
        ws.write_formula_with_format(r, 5, Formula::new(*name_ref).set_result(*def_lbl), f_lbl)?;
        ws.write_formula_with_format(
            r,
            6,
            Formula::new(format!("={cm}35")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            7,
            Formula::new(format!("={cb}35")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            8,
            Formula::new(format!("={cbu}35")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            9,
            Formula::new(format!("={ct}35")).set_result("0"),
            f_int,
        )?;
        ws.write_formula_with_format(
            r,
            10,
            Formula::new(format!("=SUM(G{xl}:J{xl})")).set_result("0"),
            f_bold,
        )?;
        ws.write_formula_with_format(
            r,
            11,
            Formula::new(format!("=IF($K$43>0,K{xl}/$K$43,0)")).set_result("0.0"),
            f_pct,
        )?;
    }

    ws.write_string_with_format(42, 5, "TOTAL", &st.total_label)?;
    for c in 6..=10u16 {
        let let_c = col_letter(c);
        ws.write_formula_with_format(
            42,
            c,
            Formula::new(format!("=SUM({let_c}39:{let_c}42)")).set_result("0"),
            &st.total_int,
        )?;
    }
    ws.write_formula_with_format(
        42,
        11,
        Formula::new("=SUM(L39:L42)").set_result("0.0"),
        &st.total_pct,
    )?;

    // 3 Native Charts below Row 42
    insert_three_charts(
        ws,
        SHEET_INPUT_1H,
        45,
        (10, 33, 0, 17, 18, 19, 20, 9),
        (38, 41, 0, 1),
        (38, 41, 5, 10),
        7,
    )?;

    Ok(())
}

/// Inserts the 3 standard presentation charts (Stacked Column, Doughnut, Horizontal Bar).
#[allow(clippy::too_many_arguments)]
fn insert_three_charts(
    ws: &mut Worksheet,
    sheet_name: &str,
    chart1_row: u32,
    hourly: (u32, u32, u16, u16, u16, u16, u16, u32), // (r1, r2, cat_c, motor_c, mobil_c, bus_c, truk_c, hdr_r)
    comp: (u32, u32, u16, u16),                       // (r1, r2, cat_c, val_c)
    dirs: (u32, u32, u16, u16),                       // (r1, r2, cat_c, val_c)
    chart3_col: u16,
) -> Result<(), XlsxError> {
    let (hr1, hr2, hcat, cm, cb, cbu, ct, hhdr) = hourly;
    let mut c1 = Chart::new(ChartType::ColumnStacked);
    c1.set_width(920).set_height(340);
    c1.title().set_name("Tren Volume Lalu Lintas Per Jam (24 Jam)");
    c1.legend().set_position(ChartLegendPosition::Top);
    c1.x_axis().set_name("Jam (WIB)");
    c1.y_axis().set_name("Jumlah Kendaraan");
    for (col_idx, hex) in [
        (cm, COL_MOTOR),
        (cb, COL_MOBIL),
        (cbu, COL_BUS),
        (ct, COL_TRUK),
    ] {
        c1.add_series()
            .set_name((sheet_name, hhdr, col_idx))
            .set_categories((sheet_name, hr1, hcat, hr2, hcat))
            .set_values((sheet_name, hr1, col_idx, hr2, col_idx))
            .set_format(
                ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(rgb(hex))),
            );
    }
    ws.insert_chart(chart1_row, 0, &c1)?;

    let chart2_row = chart1_row + 19;
    let (cr1, cr2, ccat, cval) = comp;
    let mut c2 = Chart::new(ChartType::Doughnut);
    c2.set_width(430).set_height(300).set_hole_size(55);
    c2.title().set_name("Komposisi Jenis Kendaraan");
    c2.legend().set_position(ChartLegendPosition::Bottom);
    let c2_points = [
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(rgb(COL_MOTOR))),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(rgb(COL_MOBIL))),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(rgb(COL_BUS))),
        ),
        ChartPoint::new().set_format(
            ChartFormat::new().set_solid_fill(ChartSolidFill::new().set_color(rgb(COL_TRUK))),
        ),
    ];
    let mut c2_dl = ChartDataLabel::new();
    c2_dl.show_percentage();
    c2.add_series()
        .set_name("Komposisi")
        .set_categories((sheet_name, cr1, ccat, cr2, ccat))
        .set_values((sheet_name, cr1, cval, cr2, cval))
        .set_points(&c2_points)
        .set_data_label(&c2_dl);
    ws.insert_chart(chart2_row, 0, &c2)?;

    let (dr1, dr2, dcat, dval) = dirs;
    let mut c3 = Chart::new(ChartType::Bar);
    c3.set_width(470).set_height(300);
    c3.title().set_name("Perbandingan Volume Antar Arah");
    c3.legend().set_hidden();
    c3.x_axis().set_name("Jumlah Kendaraan");
    let c3_points: Vec<ChartPoint> = (0..4)
        .map(|i| {
            ChartPoint::new().set_format(
                ChartFormat::new()
                    .set_solid_fill(ChartSolidFill::new().set_color(rgb(DIR_PALETTE[i]))),
            )
        })
        .collect();
    let mut c3_dl = ChartDataLabel::new();
    c3_dl.show_value();
    c3.add_series()
        .set_name("Total Arah")
        .set_categories((sheet_name, dr1, dcat, dr2, dcat))
        .set_values((sheet_name, dr1, dval, dr2, dval))
        .set_points(&c3_points)
        .set_data_label(&c3_dl);
    ws.insert_chart(chart2_row, chart3_col, &c3)?;

    Ok(())
}

fn build_manual_template() -> Result<Vec<u8>, XlsxError> {
    let st = Styles::new();
    let mut wb = Workbook::new();

    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_SUMMARY)?;
        build_summary_sheet(ws, &st)?;
    }
    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_INPUT_15M)?;
        build_input_15m_sheet(ws, &st)?;
    }
    {
        let ws = wb.add_worksheet();
        ws.set_name(SHEET_INPUT_1H)?;
        build_input_1h_sheet(ws, &st)?;
    }

    wb.save_to_buffer()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("docs")
                .join("Template_Manual_Counting_ATCS_Dishub.xlsx")
        });

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let bytes = build_manual_template()?;
    std::fs::write(&out_path, &bytes)?;
    println!("Generated {} ({} bytes)", out_path.display(), bytes.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip_entry_names(bytes: &[u8]) -> Vec<String> {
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
    fn test_build_manual_template_has_3_sheets_and_6_charts() {
        let bytes = build_manual_template().expect("manual template xlsx");
        assert!(bytes.starts_with(b"PK\x03\x04"));
        let entries = zip_entry_names(&bytes);
        for required in [
            "xl/worksheets/sheet1.xml",
            "xl/worksheets/sheet2.xml",
            "xl/worksheets/sheet3.xml",
            "xl/charts/chart1.xml",
            "xl/charts/chart2.xml",
            "xl/charts/chart3.xml",
            "xl/charts/chart4.xml",
            "xl/charts/chart5.xml",
            "xl/charts/chart6.xml",
        ] {
            assert!(
                entries.iter().any(|e| e == required),
                "missing zip entry {required} in {entries:?}"
            );
        }
    }
}
