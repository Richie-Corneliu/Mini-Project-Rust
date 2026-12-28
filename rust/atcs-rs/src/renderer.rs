use std::collections::HashMap;

use image::codecs::jpeg::JpegEncoder;
use image::{ColorType, ImageEncoder};

use crate::detector::BUS_CLS;
use crate::stats::ClassCounts;
use crate::tracker::TrackedDetection;
use crate::zone_counter::{ZoneCounter, ZoneEntry, class_label};

pub fn parse_hex_rgb(hex: &str, default: [u8; 3]) -> [u8; 3] {
    let h = hex.trim().trim_start_matches('#');
    if h.len() == 3 {
        let b = h.as_bytes();
        let nibble = |c: u8| -> Option<u8> {
            (c as char).to_digit(16).map(|d| (d as u8) * 17)
        };
        if let (Some(r), Some(g), Some(bl)) = (nibble(b[0]), nibble(b[1]), nibble(b[2])) {
            return [r, g, bl];
        }
        return default;
    }
    if h.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&h[0..2], 16),
            u8::from_str_radix(&h[2..4], 16),
            u8::from_str_radix(&h[4..6], 16),
        )
    {
        return [r, g, b];
    }
    default
}

fn set_pixel(rgb: &mut [u8], w: u32, h: u32, x: i32, y: i32, color: [u8; 3]) {
    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
        return;
    }
    let idx = ((y as u32 * w + x as u32) * 3) as usize;
    if idx + 2 < rgb.len() {
        rgb[idx] = color[0];
        rgb[idx + 1] = color[1];
        rgb[idx + 2] = color[2];
    }
}

pub fn fill_rect_alpha(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: [u8; 3],
    alpha: f32,
) {
    if w == 0 || h == 0 {
        return;
    }
    let sx = x1.max(0);
    let sy = y1.max(0);
    let ex = x2.min(w as i32 - 1);
    let ey = y2.min(h as i32 - 1);
    if sx > ex || sy > ey {
        return;
    }
    let a = ((alpha * 256.0) as u32).min(256);
    let inv = 256 - a;
    let cr = color[0] as u32 * a;
    let cg = color[1] as u32 * a;
    let cb = color[2] as u32 * a;
    let stride = w as usize * 3;
    for y in sy..=ey {
        let row_start = (y as usize) * stride + (sx as usize) * 3;
        let row_end = (y as usize) * stride + (ex as usize + 1) * 3;
        if row_end > rgb.len() {
            break;
        }
        for px in rgb[row_start..row_end].chunks_exact_mut(3) {
            px[0] = ((px[0] as u32 * inv + cr) >> 8) as u8;
            px[1] = ((px[1] as u32 * inv + cg) >> 8) as u8;
            px[2] = ((px[2] as u32 * inv + cb) >> 8) as u8;
        }
    }
}

fn draw_line_thick(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: [u8; 3],
    thickness: i32,
) {
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut x = x0;
    let mut y = y0;
    let r = (thickness - 1).max(0);

    loop {
        for oy in -r..=r {
            for ox in -r..=r {
                set_pixel(rgb, w, h, x + ox, y + oy, color);
            }
        }
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

fn draw_rect_outline(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: [u8; 3],
    thickness: i32,
) {
    draw_line_thick(rgb, w, h, x1, y1, x2, y1, color, thickness);
    draw_line_thick(rgb, w, h, x2, y1, x2, y2, color, thickness);
    draw_line_thick(rgb, w, h, x2, y2, x1, y2, color, thickness);
    draw_line_thick(rgb, w, h, x1, y2, x1, y1, color, thickness);
}

pub fn fill_polygon_alpha(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    poly: &[[f64; 2]],
    color: [u8; 3],
    alpha: f32,
) {
    if poly.len() < 3 || w == 0 || h == 0 {
        return;
    }
    let min_y = poly
        .iter()
        .map(|p| p[1].floor() as i32)
        .min()
        .unwrap_or(0)
        .max(0);
    let max_y = poly
        .iter()
        .map(|p| p[1].ceil() as i32)
        .max()
        .unwrap_or(0)
        .min(h as i32 - 1);

    let a = ((alpha * 256.0) as u32).min(256);
    let inv = 256 - a;
    let cr = color[0] as u32 * a;
    let cg = color[1] as u32 * a;
    let cb = color[2] as u32 * a;
    let stride = w as usize * 3;
    let max_x = w as i32 - 1;

    let mut xs = Vec::with_capacity(poly.len());
    for y in min_y..=max_y {
        xs.clear();
        let yf = y as f64 + 0.5;
        let n = poly.len();
        let mut j = n - 1;
        for i in 0..n {
            let yi = poly[i][1];
            let yj = poly[j][1];
            if (yi <= yf && yj > yf) || (yj <= yf && yi > yf) {
                let xi = poly[i][0];
                let xj = poly[j][0];
                let x = xi + (yf - yi) / (yj - yi) * (xj - xi);
                xs.push(x);
            }
            j = i;
        }
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let row_off = (y as usize) * stride;
        for pair in xs.chunks_exact(2) {
            let sx = (pair[0].ceil() as i32).max(0);
            let ex = (pair[1].floor() as i32).min(max_x);
            if sx > ex {
                continue;
            }
            let start = row_off + (sx as usize) * 3;
            let end = row_off + (ex as usize + 1) * 3;
            if end > rgb.len() {
                continue;
            }
            for px in rgb[start..end].chunks_exact_mut(3) {
                px[0] = ((px[0] as u32 * inv + cr) >> 8) as u8;
                px[1] = ((px[1] as u32 * inv + cg) >> 8) as u8;
                px[2] = ((px[2] as u32 * inv + cb) >> 8) as u8;
            }
        }
    }
}

fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x10, 0x1E, 0x01, 0x01, 0x1E],
        '6' => [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x04],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '%' => [0x19, 0x19, 0x02, 0x04, 0x08, 0x13, 0x13],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        _ => [0x00; 7],
    }
}

pub fn draw_line_public(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: [u8; 3],
    thickness: i32,
) {
    draw_line_thick(rgb, w, h, x0, y0, x1, y1, color, thickness);
}

#[derive(Debug, Clone, Default)]
pub struct RenderExtras {
    pub trails: HashMap<i64, Vec<[i32; 2]>>,
    pub show_diagnostics: bool,
    pub show_zone_labels: bool,
    pub is_night: bool,
    pub scene_luma: f32,
    pub glare_dropped: u64,
    pub reattributed_count: u64,
    pub overtake_count: u64,
}

fn draw_zone_direction_arrow(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    cx: i32,
    cy: i32,
    direction: &str,
    color: [u8; 3],
) {
    let (dx, dy) = match direction.trim().to_ascii_lowercase().as_str() {
        "up" => (0i32, -1i32),
        "down" => (0, 1),
        "left" => (-1, 0),
        "right" => (1, 0),
        "up-right" => (1, -1),
        "up-left" => (-1, -1),
        "down-right" => (1, 1),
        "down-left" => (-1, 1),
        _ => return,
    };
    let len = 16;
    let x1 = cx - dx * len / 2;
    let y1 = cy - dy * len / 2;
    let x2 = cx + dx * len / 2;
    let y2 = cy + dy * len / 2;
    draw_line_thick(rgb, w, h, x1, y1, x2, y2, [255, 255, 255], 2);
    draw_line_thick(rgb, w, h, x1, y1, x2, y2, color, 1);
    let (lx, ly, rx, ry) = if dx == 0 {
        (x2 - 5, y2 - dy * 5, x2 + 5, y2 - dy * 5)
    } else if dy == 0 {
        (x2 - dx * 5, y2 - 5, x2 - dx * 5, y2 + 5)
    } else {
        (x2 - dx * 5, y2, x2, y2 - dy * 5)
    };
    draw_line_thick(rgb, w, h, x2, y2, lx, ly, color, 1);
    draw_line_thick(rgb, w, h, x2, y2, rx, ry, color, 1);
}

fn draw_text(rgb: &mut [u8], w: u32, h: u32, x: i32, y: i32, text: &str, color: [u8; 3], scale: i32) {
    let mut cx = x;
    for ch in text.chars() {
        let rows = glyph_5x7(ch);
        for (ry, bits) in rows.iter().enumerate() {
            for rx in 0..5 {
                if (bits >> (4 - rx)) & 1 != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            set_pixel(rgb, w, h, cx + rx * scale + sx, y + (ry as i32) * scale + sy, color);
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

fn draw_rect_stroke(
    rgb: &mut [u8],
    w: u32,
    h: u32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    color: [u8; 3],
    px: i32,
) {
    let t = px.max(1) - 1;
    fill_rect_alpha(rgb, w, h, x1, y1, x2, y1 + t, color, 1.0);
    fill_rect_alpha(rgb, w, h, x1, y2 - t, x2, y2, color, 1.0);
    fill_rect_alpha(rgb, w, h, x1, y1, x1 + t, y2, color, 1.0);
    fill_rect_alpha(rgb, w, h, x2 - t, y1, x2, y2, color, 1.0);
}

const HALO_COLOR: [u8; 3] = [11, 17, 26];

fn class_color(label: &str) -> [u8; 3] {
    match label {
        "motor" => [0, 230, 64],
        "mobil" => [255, 208, 0],
        "bus" => [37, 99, 235],
        "truk" | "truk/bus" => [255, 26, 26],
        _ => [203, 213, 225],
    }
}

fn class_text_color(label: &str) -> [u8; 3] {
    if matches!(label, "bus" | "truk" | "truk/bus") {
        [255, 255, 255]
    } else {
        HALO_COLOR
    }
}

pub fn render_and_encode_jpeg(
    rgb_src: &[u8],
    w: u32,
    h: u32,
    node_name: &str,
    zones: &[ZoneEntry],
    tracked: &[TrackedDetection],
    counter: &ZoneCounter,
    counts: &ClassCounts,
    fps: f64,
    occupancy: u32,
) -> Option<Vec<u8>> {
    let mut labels = HashMap::with_capacity(tracked.len());
    for td in tracked {
        labels.insert(
            td.tracker_id,
            counter.resolved_label_for_track(td.tracker_id, td.det.class_id),
        );
    }
    render_and_encode_jpeg_with_labels(
        rgb_src, w, h, node_name, zones, tracked, &labels, counts, fps, occupancy,
    )
}

pub fn render_and_encode_jpeg_with_labels(
    rgb_src: &[u8],
    w: u32,
    h: u32,
    node_name: &str,
    zones: &[ZoneEntry],
    tracked: &[TrackedDetection],
    resolved_labels: &HashMap<i64, &'static str>,
    counts: &ClassCounts,
    fps: f64,
    occupancy: u32,
) -> Option<Vec<u8>> {
    let extras = RenderExtras {
        show_zone_labels: true,
        ..Default::default()
    };
    render_and_encode_jpeg_with_extras(
        rgb_src,
        w,
        h,
        node_name,
        zones,
        tracked,
        resolved_labels,
        counts,
        fps,
        occupancy,
        &extras,
    )
}

pub fn render_and_encode_jpeg_with_extras(
    rgb_src: &[u8],
    w: u32,
    h: u32,
    node_name: &str,
    zones: &[ZoneEntry],
    tracked: &[TrackedDetection],
    resolved_labels: &HashMap<i64, &'static str>,
    counts: &ClassCounts,
    fps: f64,
    occupancy: u32,
    extras: &RenderExtras,
) -> Option<Vec<u8>> {
    let expected = (w as usize) * (h as usize) * 3;
    if rgb_src.len() < expected || w == 0 || h == 0 {
        return None;
    }
    let mut buf = rgb_src[..expected].to_vec();

    // 1. Zones + optional name pill & direction arrow
    for z in zones {
        let color = parse_hex_rgb(&z.color, [234, 179, 8]);
        fill_polygon_alpha(&mut buf, w, h, &z.polygon, color, 0.16);
        let n = z.polygon.len();
        if n == 0 {
            continue;
        }
        let mut sx = 0.0f64;
        let mut sy = 0.0f64;
        for i in 0..n {
            let p1 = z.polygon[i];
            let p2 = z.polygon[(i + 1) % n];
            sx += p1[0];
            sy += p1[1];
            draw_line_thick(
                &mut buf,
                w,
                h,
                p1[0].round() as i32,
                p1[1].round() as i32,
                p2[0].round() as i32,
                p2[1].round() as i32,
                color,
                2,
            );
        }
        if extras.show_zone_labels && n >= 3 {
            let cx = (sx / n as f64).round() as i32;
            let cy = (sy / n as f64).round() as i32;
            let zlabel = z.name.trim();
            if !zlabel.is_empty() {
                let lw = (zlabel.len() as i32) * 6 + 10;
                let lx = (cx - lw / 2).clamp(4, (w as i32 - lw - 4).max(4));
                let ly = (cy - 22).clamp(4, (h as i32 - 16).max(4));
                fill_rect_alpha(&mut buf, w, h, lx, ly, lx + lw, ly + 13, [11, 17, 26], 0.72);
                draw_text(&mut buf, w, h, lx + 5, ly + 3, zlabel, color, 1);
            }
            draw_zone_direction_arrow(&mut buf, w, h, cx, cy + 4, &z.direction, color);
        }
    }

    // 2. Trajectory trails for confirmed vehicles
    for td in tracked {
        if td.tracker_id < 0 {
            continue;
        }
        let Some(trail) = extras.trails.get(&td.tracker_id) else {
            continue;
        };
        if trail.len() < 2 {
            continue;
        }
        let lbl = resolved_labels
            .get(&td.tracker_id)
            .copied()
            .unwrap_or_else(|| class_label(td.det.class_id));
        let col = class_color(lbl);
        let segs = trail.len() - 1;
        for (i, pair) in trail.windows(2).enumerate() {
            let fade = (i + 1) as f32 / segs as f32;
            let tc = [
                (col[0] as f32 * (0.45 + 0.55 * fade)) as u8,
                (col[1] as f32 * (0.45 + 0.55 * fade)) as u8,
                (col[2] as f32 * (0.45 + 0.55 * fade)) as u8,
            ];
            draw_line_thick(
                &mut buf,
                w,
                h,
                pair[0][0],
                pair[0][1],
                pair[1][0],
                pair[1][1],
                tc,
                if i + 2 >= segs { 2 } else { 1 },
            );
        }
    }

    // 3. Tracked detections (skip unconfirmed tracker_id < 0)
    let mut confirmed_count = 0usize;
    for td in tracked {
        if td.tracker_id < 0 {
            continue;
        }
        confirmed_count += 1;
        let lbl = resolved_labels
            .get(&td.tracker_id)
            .copied()
            .unwrap_or_else(|| class_label(td.det.class_id));
        let col = class_color(lbl);
        let x1 = td.det.xyxy[0].round() as i32;
        let y1 = td.det.xyxy[1].round() as i32;
        let x2 = td.det.xyxy[2].round() as i32;
        let y2 = td.det.xyxy[3].round() as i32;
        let thick = if (x2 - x1).min(y2 - y1) >= 120 { 3 } else { 2 };
        draw_rect_stroke(&mut buf, w, h, x1 - 1, y1 - 1, x2 + 1, y2 + 1, HALO_COLOR, thick + 2);
        draw_rect_stroke(&mut buf, w, h, x1, y1, x2, y2, col, thick);
        let tag = if extras.show_diagnostics {
            let area = td.det.area().round() as i32;
            format!(
                "#{} {} {}% {}PX",
                td.tracker_id,
                lbl,
                (td.det.confidence * 100.0).round() as i32,
                area
            )
        } else {
            format!("#{} {}", td.tracker_id, lbl)
        };
        let tag_w = (tag.len() as i32) * 6 + 6;
        let ty = (y1 - 12).max(2);
        fill_rect_alpha(&mut buf, w, h, x1 - 1, ty, x1 - 1 + tag_w, ty + 11, col, 1.0);
        draw_text(&mut buf, w, h, x1 + 2, ty + 2, &tag, class_text_color(lbl), 1);

        if extras.show_diagnostics {
            let dtag = if td.det.class_id == BUS_CLS && td.det.effective_bus_min_area > 0.0 {
                Some(format!("BMIN {}", td.det.effective_bus_min_area.round() as i32))
            } else if td.det.effective_truck_min_area > 0.0 {
                Some(format!("TMIN {}", td.det.effective_truck_min_area.round() as i32))
            } else {
                None
            };
            if let Some(dtag) = dtag {
                let dw = (dtag.len() as i32) * 6 + 6;
                let dy = (y2 + 2).min(h as i32 - 12);
                fill_rect_alpha(&mut buf, w, h, x1, dy, x1 + dw, dy + 10, [15, 23, 42], 0.72);
                draw_text(&mut buf, w, h, x1 + 3, dy + 2, &dtag, [203, 213, 225], 1);
            }
        }
    }

    // 4. Top-left HUD pill
    let seg_m = format!("MTR {}  ", counts.motor);
    let seg_b = format!("MBL {}  ", counts.mobil);
    let seg_bus = format!("BUS {}  ", counts.bus);
    let seg_t = format!("TRK {}  ", counts.truk);
    let seg_tot = format!("TOT {}", counts.total());
    let line2_w = ((seg_m.len() + seg_b.len() + seg_bus.len() + seg_t.len() + seg_tot.len()) as i32) * 6;
    let hud_w = 390.max(line2_w + 18).min(w as i32 - 20);
    let hud_h = 54;
    fill_rect_alpha(&mut buf, w, h, 10, 10, 10 + hud_w, 10 + hud_h, [11, 17, 26], 0.76);
    draw_rect_outline(&mut buf, w, h, 10, 10, 10 + hud_w, 10 + hud_h, [38, 51, 69], 1);
    let line1 = format!("{} | FPS {:.1} | OCC {}", node_name, fps, occupancy);
    draw_text(&mut buf, w, h, 18, 18, &line1, [248, 250, 252], 1);
    let mut hx = 18i32;
    for (seg, scol) in [
        (&seg_m, class_color("motor")),
        (&seg_b, class_color("mobil")),
        (&seg_bus, class_color("bus")),
        (&seg_t, class_color("truk")),
        (&seg_tot, [248, 250, 252]),
    ] {
        draw_text(&mut buf, w, h, hx, 36, seg, scol, 1);
        hx += (seg.len() as i32) * 6;
    }

    // 5. Optional top-right Diagnostics HUD
    if extras.show_diagnostics && w >= 520 {
        let diag_w = 228;
        let diag_h = 54;
        let dx1 = (w as i32 - diag_w - 10).max(10);
        fill_rect_alpha(&mut buf, w, h, dx1, 10, dx1 + diag_w, 10 + diag_h, [11, 17, 26], 0.86);
        draw_rect_outline(&mut buf, w, h, dx1, 10, dx1 + diag_w, 10 + diag_h, [56, 189, 248], 1);
        let mode_lbl = if extras.is_night { "NIGHT" } else { "DAY" };
        let d1 = format!(
            "{} L={} | TRK {} | {}X{}",
            mode_lbl,
            extras.scene_luma.round() as i32,
            confirmed_count,
            w,
            h
        );
        let d2 = format!(
            "GLR {} | REA {} | OVT {}",
            extras.glare_dropped, extras.reattributed_count, extras.overtake_count
        );
        draw_text(&mut buf, w, h, dx1 + 8, 19, &d1, [56, 189, 248], 1);
        draw_text(&mut buf, w, h, dx1 + 8, 37, &d2, [241, 245, 249], 1);
    }

    let mut jpg = Vec::with_capacity(64 * 1024);
    let encoder = JpegEncoder::new_with_quality(&mut jpg, 72);
    encoder
        .write_image(&buf, w, h, ColorType::Rgb8.into())
        .ok()?;
    Some(jpg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CanonicalZone;
    use crate::detector::{CAR_CLS, Detection};
    use crate::zone_counter::{ZoneCounter, ZoneCounterConfig};

    #[test]
    fn test_render_hud_and_jpeg_magic() {
        let w = 640u32;
        let h = 360u32;
        let rgb = vec![40u8; (w * h * 3) as usize];
        let zone = CanonicalZone {
            id: "z1".to_string(),
            name: "Utama".to_string(),
            direction: "all".to_string(),
            color: "#22c55e".to_string(),
            points: vec![[50, 50], [300, 50], [300, 250], [50, 250]],
            polygon: vec![[50, 50], [300, 50], [300, 250], [50, 250]],
        };
        let counter = ZoneCounter::new(&[zone], ZoneCounterConfig::default());
        let dets = vec![TrackedDetection {
            det: Detection::new([100.0, 100.0, 200.0, 180.0], 0.9, CAR_CLS),
            tracker_id: 7,
        }];
        let counts = ClassCounts {
            motor: 3,
            mobil: 2,
            bus: 1,
            truk: 1,
        };
        let jpg = render_and_encode_jpeg(
            &rgb,
            w,
            h,
            "Simpang Omnia",
            &counter.zones,
            &dets,
            &counter,
            &counts,
            24.5,
            1,
        )
        .expect("jpeg output");
        assert!(jpg.len() > 500);
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
    }

    #[test]
    fn test_renderer_skips_unconfirmed_detections() {
        let w = 400u32;
        let h = 300u32;
        let rgb = vec![0u8; (w * h * 3) as usize];
        let counts = ClassCounts::default();
        let labels = HashMap::new();

        let jpg_empty = render_and_encode_jpeg_with_labels(
            &rgb,
            w,
            h,
            "Test",
            &[],
            &[],
            &labels,
            &counts,
            25.0,
            0,
        )
        .unwrap();

        let unconfirmed = vec![TrackedDetection {
            det: Detection::new([100.0, 100.0, 200.0, 180.0], 0.40, CAR_CLS),
            tracker_id: -1,
        }];
        let jpg_unconfirmed = render_and_encode_jpeg_with_labels(
            &rgb,
            w,
            h,
            "Test",
            &[],
            &unconfirmed,
            &labels,
            &counts,
            25.0,
            0,
        )
        .unwrap();
        assert_eq!(jpg_empty, jpg_unconfirmed);

        let confirmed = vec![TrackedDetection {
            det: Detection::new([100.0, 100.0, 200.0, 180.0], 0.85, CAR_CLS),
            tracker_id: 1,
        }];
        let jpg_confirmed = render_and_encode_jpeg_with_labels(
            &rgb,
            w,
            h,
            "Test",
            &[],
            &confirmed,
            &labels,
            &counts,
            25.0,
            0,
        )
        .unwrap();
        assert_ne!(jpg_empty, jpg_confirmed);
    }

    #[test]
    fn test_renderer_trails_and_diagnostics_hud() {
        let w = 640u32;
        let h = 360u32;
        let rgb = vec![24u8; (w * h * 3) as usize];
        let counts = ClassCounts { motor: 1, mobil: 1, bus: 0, truk: 0 };
        let labels = HashMap::new();
        let mut det = Detection::new([120.0, 100.0, 220.0, 190.0], 0.88, CAR_CLS);
        det.effective_truck_min_area = 14000.0;
        let tracked = vec![TrackedDetection { det, tracker_id: 9 }];
        let mut trails = HashMap::new();
        trails.insert(9, vec![[110, 140], [130, 142], [150, 145], [170, 145]]);
        let extras = RenderExtras {
            trails,
            show_diagnostics: true,
            show_zone_labels: true,
            is_night: true,
            scene_luma: 48.0,
            glare_dropped: 3,
            reattributed_count: 2,
            overtake_count: 1,
        };
        let jpg_diag = render_and_encode_jpeg_with_extras(
            &rgb, w, h, "Simpang Uji", &[], &tracked, &labels, &counts, 22.0, 15, &extras,
        )
        .expect("diag jpeg");
        let jpg_plain = render_and_encode_jpeg_with_extras(
            &rgb, w, h, "Simpang Uji", &[], &tracked, &labels, &counts, 22.0, 15, &RenderExtras::default(),
        )
        .expect("plain jpeg");
        assert_eq!(&jpg_diag[..2], &[0xFF, 0xD8]);
        assert_ne!(jpg_diag, jpg_plain);
    }

    #[test]
    fn test_traffic_light_palette_and_halo_outline() {
        assert_eq!(class_color("motor"), [0, 230, 64]);
        assert_eq!(class_color("mobil"), [255, 208, 0]);
        assert_eq!(class_color("bus"), [37, 99, 235]);
        assert_eq!(class_color("truk"), [255, 26, 26]);
        assert_eq!(class_color("truk/bus"), [255, 26, 26]);
        assert_eq!(class_text_color("motor"), HALO_COLOR);
        assert_eq!(class_text_color("mobil"), HALO_COLOR);
        assert_eq!(class_text_color("bus"), [255, 255, 255]);
        assert_eq!(class_text_color("truk"), [255, 255, 255]);
        assert_eq!(class_text_color("truk/bus"), [255, 255, 255]);

        let w = 200u32;
        let h = 200u32;
        let mut buf = vec![128u8; (w * h * 3) as usize];
        draw_rect_stroke(&mut buf, w, h, 49, 49, 101, 101, HALO_COLOR, 4);
        draw_rect_stroke(&mut buf, w, h, 50, 50, 100, 100, class_color("truk"), 2);
        let px = |x: u32, y: u32| -> [u8; 3] {
            let i = ((y * w + x) * 3) as usize;
            [buf[i], buf[i + 1], buf[i + 2]]
        };
        assert_eq!(px(49, 75), HALO_COLOR);
        assert_eq!(px(50, 75), [255, 26, 26]);
        assert_eq!(px(51, 75), [255, 26, 26]);
        assert_eq!(px(52, 75), HALO_COLOR);
        assert_eq!(px(53, 75), [128, 128, 128]);
    }

    #[test]
    fn test_four_class_palette_and_bus_badge() {
        assert_eq!(class_color("bus"), [37, 99, 235]);
        assert_eq!(class_text_color("bus"), [255, 255, 255]);

        let w = 640u32;
        let h = 360u32;
        let rgb = vec![30u8; (w * h * 3) as usize];
        let mut bus_det = Detection::new([120.0, 100.0, 300.0, 220.0], 0.92, BUS_CLS);
        bus_det.effective_bus_min_area = 9000.0;
        let tracked = vec![TrackedDetection {
            det: bus_det,
            tracker_id: 42,
        }];
        let mut labels = HashMap::new();
        labels.insert(42, "bus");
        let counts = ClassCounts {
            motor: 12,
            mobil: 8,
            bus: 3,
            truk: 2,
        };
        let extras = RenderExtras {
            show_diagnostics: true,
            show_zone_labels: true,
            ..Default::default()
        };
        let jpg = render_and_encode_jpeg_with_extras(
            &rgb,
            w,
            h,
            "Simpang Bus",
            &[],
            &tracked,
            &labels,
            &counts,
            24.0,
            25,
            &extras,
        )
        .expect("4-class jpeg");
        assert_eq!(&jpg[..2], &[0xFF, 0xD8]);
        assert_eq!(&jpg[jpg.len() - 2..], &[0xFF, 0xD9]);
    }
}
