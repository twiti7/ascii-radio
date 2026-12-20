use super::*;
use ratatui::buffer::Buffer;

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, a: &AudioAnalyzer, t: &Theme) {
    let stacked = area.width < 37 && area.height >= 12;
    let (w, h) = if stacked {
        (area.width, area.height / 2)
    } else {
        (area.width / 2, area.height)
    };
    for (i, channel) in ["L", "R"].into_iter().enumerate() {
        let x = if i == 1 && !stacked {
            area.right() - w
        } else {
            area.x
        };
        let y = if i == 1 && stacked {
            area.bottom() - h
        } else {
            area.y
        };
        dial(
            frame.buffer_mut(),
            Rect::new(x, y, w, h),
            channel,
            a.analog_rms[i],
            t,
        );
    }
}

// Braille maps two columns and four rows of dots into each terminal cell.
fn dot(buf: &mut Buffer, r: Rect, x: i32, y: i32, ascii: Option<char>, color: ColorAlias) {
    if x < 0 || y < 0 || x >= 2 * i32::from(r.width) || y >= 4 * i32::from(r.height) {
        return;
    }
    let cell = &mut buf[(r.x + x as u16 / 2, r.y + y as u16 / 4)];
    let ch = ascii.unwrap_or_else(|| {
        const MASK: [[u32; 4]; 2] = [[1, 2, 4, 64], [8, 16, 32, 128]];
        let bits = cell.symbol().chars().next().unwrap_or(' ') as u32;
        let old = if (0x2800..=0x28ff).contains(&bits) {
            bits
        } else {
            0x2800
        };
        char::from_u32(old | MASK[x as usize % 2][y as usize % 4]).unwrap()
    });
    cell.set_char(ch).set_fg(color);
}

fn dial(buf: &mut Buffer, r: Rect, channel: &str, rms: f32, t: &Theme) {
    let db = 20.0 * rms.clamp(0.000001, 1.0).log10();
    let pos = ((db + 36.0) / 36.0).clamp(0.0, 1.0);
    let w = i32::from(r.width);
    let h = i32::from(r.height);
    let footer = h >= 6 && w >= 12;
    let labels = h >= 5 && w >= 16;
    let cx = w - 1;
    let cy = 4 * (h - 1 - i32::from(footer)) + 1;
    let top = if labels { 5 } else { 1 };
    let radius = (w - if labels { 4 } else { 2 }) as f32;
    let arc = |p: f32| {
        let angle = (p - 0.5) * 1.8;
        let x = cx + (radius * angle.sin() / 0.9_f32.sin()).round() as i32;
        let y = cy - ((cy - top) as f32 * angle.cos()).round() as i32;
        (x, y)
    };
    let samples = w * 4 + h * 4;
    for i in 0..=samples {
        let p = i as f32 / samples as f32;
        let (x, y) = arc(p);
        let hot = p >= 5.0 / 6.0;
        let color = if hot { t.vu_high } else { t.secondary };
        dot(
            buf,
            r,
            x,
            y,
            t.ascii_only.then_some(if hot { '#' } else { '.' }),
            color,
        );
        if hot {
            dot(buf, r, x, y + 1, t.ascii_only.then_some('#'), color);
        }
    }
    if labels {
        let step = if w >= 36 {
            1
        } else if w >= 23 {
            2
        } else {
            3
        };
        for n in 0..=12 {
            let (x, y) = arc(n as f32 / 12.0);
            let color = if n >= 10 { t.vu_high } else { t.text };
            if n % 2 == 0 || w >= 36 {
                for dy in 0..=if n % 2 == 0 { 2 } else { 1 } {
                    dot(buf, r, x, y + dy, t.ascii_only.then_some('|'), color);
                }
            }
            if n % (step * 2) == 0 {
                let label = (n * 3 - 36).to_string();
                let left = (x / 2 - label.len() as i32 / 2).clamp(0, w - label.len() as i32);
                buf.set_string(
                    r.x + left as u16,
                    r.y + (y / 4 - 1) as u16,
                    label,
                    Style::default().fg(color),
                );
            }
        }
    }
    let (tx, ty) = arc(pos);
    let dx = tx - cx;
    let dy = ty - cy;
    let glyph = if dx.abs() * 4 < dy.abs() {
        '|'
    } else if dx < 0 {
        '\\'
    } else {
        '/'
    };
    let steps = if t.ascii_only {
        (tx / 2 - cx / 2).abs().max((ty / 4 - cy / 4).abs())
    } else {
        dx.abs().max(dy.abs())
    }
    .max(1);
    for i in 0..=steps {
        dot(
            buf,
            r,
            cx + dx * i / steps,
            cy + dy * i / steps,
            t.ascii_only.then_some(glyph),
            t.accent,
        );
    }
    let pivot = if footer {
        if t.ascii_only {
            "o"
        } else {
            "●"
        }
    } else {
        channel
    };
    buf.set_string(
        r.x + (cx / 2) as u16,
        r.y + (cy / 4) as u16,
        pivot,
        Style::default().fg(t.primary).add_modifier(Modifier::BOLD),
    );
    if footer {
        let value = if db <= -60.0 {
            " --.-".into()
        } else {
            format!("{db:5.1}")
        };
        let line = if w >= 18 {
            format!("{channel}  VU  {value} dBFS")
        } else {
            format!("{channel} {value} dB")
        };
        buf.set_string(
            r.x + (r.width - line.len() as u16) / 2,
            r.bottom() - 1,
            line,
            Style::default().fg(if db >= -6.0 { t.vu_high } else { t.primary }),
        );
    }
}
