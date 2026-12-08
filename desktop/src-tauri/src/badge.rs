//! Native taskbar attention badge (32x32 RGBA overlay on Windows, badge count on macOS/Linux),
//! Windows taskbar progress bar status, and one-shot user-attention signaling when urgent items
//! arrive while unfocused.

#[cfg(target_os = "windows")]
use tauri::image::Image;
use tauri::{
    UserAttentionType, WebviewWindow,
    window::{ProgressBarState, ProgressBarStatus},
};

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const SIZE: usize = 32;

// Warm amber (#d97706) for urgent approvals/questions, live-blue (#3b82f6) for unread/completed.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const URGENT_FILL: [u8; 3] = [0xd9, 0x77, 0x06];
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const URGENT_RING: [u8; 3] = [0x92, 0x40, 0x0e];
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const NORMAL_FILL: [u8; 3] = [0x3b, 0x82, 0xf6];
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const NORMAL_RING: [u8; 3] = [0x1d, 0x4e, 0xd8];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskbarProgress {
    None,
    Indeterminate,
    Paused,
    Error,
}

#[derive(Debug, Default)]
pub struct BadgeTracker {
    applied: Option<(u32, bool)>,
    applied_progress: Option<TaskbarProgress>,
    last_urgent_count: u32,
}

impl BadgeTracker {
    pub fn update(
        &mut self,
        window: &WebviewWindow,
        count: u32,
        urgent: bool,
        active_agents: u32,
        failures: u32,
    ) {
        let effective_urgent = count > 0 && urgent;
        let urgent_count = if effective_urgent { count } else { 0 };

        if urgent_count > self.last_urgent_count && !window.is_focused().unwrap_or(true) {
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
        }
        self.last_urgent_count = urgent_count;

        let desired = (count, effective_urgent);
        if self.applied != Some(desired) && apply_platform_badge(window, count, effective_urgent) {
            self.applied = Some(desired);
        }

        let desired_progress = if failures > 0 {
            TaskbarProgress::Error
        } else if effective_urgent {
            TaskbarProgress::Paused
        } else if active_agents > 0 {
            TaskbarProgress::Indeterminate
        } else {
            TaskbarProgress::None
        };
        if self.applied_progress != Some(desired_progress)
            && apply_progress_bar(window, desired_progress)
        {
            self.applied_progress = Some(desired_progress);
        }
    }
}

fn apply_progress_bar(window: &WebviewWindow, state: TaskbarProgress) -> bool {
    let progress_state = match state {
        TaskbarProgress::None => ProgressBarState {
            status: Some(ProgressBarStatus::None),
            progress: None,
        },
        TaskbarProgress::Indeterminate => ProgressBarState {
            status: Some(ProgressBarStatus::Indeterminate),
            progress: None,
        },
        TaskbarProgress::Paused => ProgressBarState {
            status: Some(ProgressBarStatus::Paused),
            progress: Some(100),
        },
        TaskbarProgress::Error => ProgressBarState {
            status: Some(ProgressBarStatus::Error),
            progress: Some(100),
        },
    };
    window.set_progress_bar(progress_state).is_ok()
}

#[cfg(target_os = "windows")]
fn apply_platform_badge(window: &WebviewWindow, count: u32, urgent: bool) -> bool {
    if count == 0 {
        window.set_overlay_icon(None).is_ok()
    } else {
        let icon = render_badge(count, urgent);
        window.set_overlay_icon(Some(icon)).is_ok()
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_platform_badge(window: &WebviewWindow, count: u32, _urgent: bool) -> bool {
    let value = if count == 0 {
        None
    } else {
        Some(i64::from(count))
    };
    window.set_badge_count(value).is_ok()
}

#[cfg(target_os = "windows")]
fn render_badge(count: u32, urgent: bool) -> Image<'static> {
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    let fill = if urgent { URGENT_FILL } else { NORMAL_FILL };
    let ring = if urgent { URGENT_RING } else { NORMAL_RING };

    // Anti-aliased circle centered at (15.5, 15.5) with radius 14.5 and subtle 1.5px rim.
    let center = 15.5_f32;
    let outer_radius = 14.5_f32;
    let inner_radius = 13.0_f32;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            let alpha = (outer_radius + 0.5 - dist).clamp(0.0, 1.0);
            if alpha <= 0.0 {
                continue;
            }
            let ring_mix = (dist - inner_radius).clamp(0.0, 1.0);
            let r = lerp_u8(fill[0], ring[0], ring_mix);
            let g = lerp_u8(fill[1], ring[1], ring_mix);
            let b = lerp_u8(fill[2], ring[2], ring_mix);
            let a = (alpha * 255.0).round() as u8;
            put_pixel(&mut rgba, x, y, [r, g, b, a]);
        }
    }

    draw_count(&mut rgba, count);
    Image::new_owned(rgba, SIZE as u32, SIZE as u32)
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn lerp_u8(from: u8, to: u8, t: f32) -> u8 {
    let value = f32::from(from) + (f32::from(to) - f32::from(from)) * t;
    value.round().clamp(0.0, 255.0) as u8
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn put_pixel(rgba: &mut [u8], x: usize, y: usize, color: [u8; 4]) {
    if x >= SIZE || y >= SIZE {
        return;
    }
    let idx = (y * SIZE + x) * 4;
    rgba[idx] = color[0];
    rgba[idx + 1] = color[1];
    rgba[idx + 2] = color[2];
    rgba[idx + 3] = color[3];
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn draw_count(rgba: &mut [u8], count: u32) {
    let white = [0xff, 0xff, 0xff, 0xff];
    if count < 10 {
        let glyph = DIGITS_5X7[count as usize];
        draw_glyph(rgba, &glyph, 5, 11, 9, 2, white);
    } else if count < 100 {
        let tens = (count / 10) as usize;
        let ones = (count % 10) as usize;
        draw_glyph(rgba, &DIGITS_4X7[tens], 4, 7, 9, 2, white);
        draw_glyph(rgba, &DIGITS_4X7[ones], 4, 17, 9, 2, white);
    } else {
        // Render "99+" with 3x5 glyphs at 2x scale (6 + 1 + 6 + 1 + 6 = 20px wide, 10px tall).
        draw_glyph(rgba, &GLYPH_3X5_NINE, 3, 6, 11, 2, white);
        draw_glyph(rgba, &GLYPH_3X5_NINE, 3, 13, 11, 2, white);
        draw_glyph(rgba, &GLYPH_3X5_PLUS, 3, 20, 11, 2, white);
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
fn draw_glyph(
    rgba: &mut [u8],
    rows: &[u8],
    width: usize,
    origin_x: usize,
    origin_y: usize,
    scale: usize,
    color: [u8; 4],
) {
    for (row_idx, &bits) in rows.iter().enumerate() {
        for col in 0..width {
            let mask = 1u8 << (width - 1 - col);
            if bits & mask == 0 {
                continue;
            }
            for sy in 0..scale {
                for sx in 0..scale {
                    put_pixel(
                        rgba,
                        origin_x + col * scale + sx,
                        origin_y + row_idx * scale + sy,
                        color,
                    );
                }
            }
        }
    }
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const DIGITS_5X7: [[u8; 7]; 10] = [
    [
        0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
    ], // 0
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ], // 1
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
    ], // 2
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
    ], // 3
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ], // 4
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ], // 5
    [
        0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
    ], // 6
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b00100, 0b00100, 0b00100,
    ], // 7
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ], // 8
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
    ], // 9
];

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const DIGITS_4X7: [[u8; 7]; 10] = [
    [0b0110, 0b1001, 0b1001, 0b1001, 0b1001, 0b1001, 0b0110], // 0
    [0b0010, 0b0110, 0b0010, 0b0010, 0b0010, 0b0010, 0b0111], // 1
    [0b0110, 0b1001, 0b0001, 0b0010, 0b0100, 0b1000, 0b1111], // 2
    [0b1110, 0b0001, 0b0001, 0b0110, 0b0001, 0b0001, 0b1110], // 3
    [0b1001, 0b1001, 0b1001, 0b1111, 0b0001, 0b0001, 0b0001], // 4
    [0b1111, 0b1000, 0b1110, 0b0001, 0b0001, 0b1001, 0b0110], // 5
    [0b0110, 0b1000, 0b1110, 0b1001, 0b1001, 0b1001, 0b0110], // 6
    [0b1111, 0b0001, 0b0010, 0b0010, 0b0100, 0b0100, 0b0100], // 7
    [0b0110, 0b1001, 0b1001, 0b0110, 0b1001, 0b1001, 0b0110], // 8
    [0b0110, 0b1001, 0b1001, 0b0111, 0b0001, 0b0001, 0b0110], // 9
];

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const GLYPH_3X5_NINE: [u8; 5] = [0b111, 0b101, 0b111, 0b001, 0b111];

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const GLYPH_3X5_PLUS: [u8; 5] = [0b000, 0b010, 0b111, 0b010, 0b000];
