use crate::audio::analyzer::AudioAnalyzer;
use crate::ui::theme::Theme;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde::{Deserialize, Serialize};
mod analog;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum VisualizerMode {
    #[default]
    SpectrumBars,
    StereoVu,
    AnalogVu,
    MirrorBars,
    RetroLed,
    WaveformMiniVu,
    EcoMinimal,
}

impl VisualizerMode {
    pub fn next(self) -> Self {
        match self {
            Self::SpectrumBars => Self::StereoVu,
            Self::StereoVu => Self::AnalogVu,
            Self::AnalogVu => Self::MirrorBars,
            Self::MirrorBars => Self::RetroLed,
            Self::RetroLed => Self::WaveformMiniVu,
            Self::WaveformMiniVu => Self::EcoMinimal,
            Self::EcoMinimal => Self::SpectrumBars,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::SpectrumBars => "1/7 SPECTRUM BARS",
            Self::StereoVu => "2/7 STEREO VU METER",
            Self::AnalogVu => "3/7 ANALOG VU",
            Self::MirrorBars => "4/7 MIRROR SPECTRUM",
            Self::RetroLed => "5/7 RETRO LED EQ",
            Self::WaveformMiniVu => "6/7 WAVE + MINI VU",
            Self::EcoMinimal => "7/7 ECO MINIMAL (LOW CPU)",
        }
    }

    pub fn needs_fft(self) -> bool {
        matches!(self, Self::SpectrumBars | Self::MirrorBars | Self::RetroLed)
    }
}

pub fn desired_bar_count(area: Rect) -> usize {
    let w = area.width as usize;
    if w < 16 {
        8
    } else {
        (w / 2).clamp(10, 48)
    }
}

pub fn render_visualizer(
    frame: &mut Frame<'_>,
    area: Rect,
    mode: VisualizerMode,
    analyzer: &AudioAnalyzer,
    theme: &Theme,
) {
    if area.width < 6 || area.height < 3 {
        return;
    }

    match mode {
        VisualizerMode::SpectrumBars => render_spectrum_bars(frame, area, analyzer, theme),
        VisualizerMode::StereoVu => render_stereo_vu(frame, area, analyzer, theme),
        VisualizerMode::AnalogVu => analog::render(frame, area, analyzer, theme),
        VisualizerMode::MirrorBars => render_mirror_bars(frame, area, analyzer, theme),
        VisualizerMode::RetroLed => render_retro_led(frame, area, analyzer, theme),
        VisualizerMode::WaveformMiniVu => render_waveform_mini_vu(frame, area, analyzer, theme),
        VisualizerMode::EcoMinimal => render_eco_minimal(frame, area, analyzer, theme),
    }
}

fn bar_color(ratio: f32, theme: &Theme) -> ColorAlias {
    if ratio >= 0.80 {
        theme.vu_high
    } else if ratio >= 0.50 {
        theme.vu_mid
    } else {
        theme.vu_low
    }
}
type ColorAlias = ratatui::style::Color;

fn render_spectrum_bars(
    frame: &mut Frame<'_>,
    area: Rect,
    analyzer: &AudioAnalyzer,
    theme: &Theme,
) {
    let n_bars = desired_bar_count(area).min(analyzer.bars.len());
    let has_footer = area.height >= 5;
    let chart_h = if has_footer {
        (area.height - 1) as usize
    } else {
        area.height as usize
    };
    let bar_w = (area.width as usize / n_bars).max(1);
    let total_w = n_bars * bar_w;
    let left_pad = (area.width as usize).saturating_sub(total_w) / 2;

    let sub_blocks: &[char] = if theme.ascii_only {
        &[' ', '.', ':', '-', '=', '+', '*', '#']
    } else {
        &[' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
    };
    let peak_ch = if theme.ascii_only { '-' } else { '▔' };
    let full_ch = *sub_blocks.last().unwrap();
    let buf = frame.buffer_mut();

    for row_from_top in 0..chart_h {
        let y = area.y + row_from_top as u16;
        let row_from_bottom = chart_h - 1 - row_from_top;
        let row_ratio = (row_from_bottom as f32 + 0.5) / chart_h as f32;
        let row_floor = row_from_bottom as f32;

        for b in 0..n_bars {
            let val = analyzer.bars[b].clamp(0.0, 1.0);
            let peak = analyzer.bar_peaks[b].clamp(0.0, 1.0);

            let val_units = val * chart_h as f32;
            let peak_row = ((peak * chart_h as f32).floor() as usize).min(chart_h - 1);

            let glyph = if val_units >= row_floor + 1.0 {
                full_ch
            } else if val_units > row_floor {
                let frac = val_units - row_floor;
                let idx = ((frac * (sub_blocks.len() - 1) as f32).round() as usize)
                    .clamp(1, sub_blocks.len() - 1);
                sub_blocks[idx]
            } else if peak > 0.04 && row_from_bottom == peak_row {
                peak_ch
            } else {
                ' '
            };

            let color = if glyph == peak_ch && val_units <= row_floor {
                theme.vu_peak
            } else {
                bar_color(row_ratio, theme)
            };

            let fill_cols = if bar_w >= 2 { bar_w - 1 } else { 1 };
            let base_x = area.x + (left_pad + b * bar_w) as u16;
            for dx in 0..fill_cols {
                let x = base_x + dx as u16;
                if x < area.x + area.width {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_char(glyph).set_fg(color);
                    }
                }
            }
        }
    }

    if has_footer {
        let labels = fit_freq_axis(area.width as usize);
        buf.set_stringn(
            area.x,
            area.y + chart_h as u16,
            labels,
            area.width as usize,
            Style::default().fg(theme.muted),
        );
    }
}

fn render_mirror_bars(frame: &mut Frame<'_>, area: Rect, analyzer: &AudioAnalyzer, theme: &Theme) {
    let n_bars = desired_bar_count(area).min(analyzer.bars.len());
    let h = area.height as usize;
    let mid = h / 2;
    let half_h = mid.max(1);
    let bar_w = (area.width as usize / n_bars).max(1);
    let total_w = n_bars * bar_w;
    let left_pad = (area.width as usize).saturating_sub(total_w) / 2;

    let up_ch = if theme.ascii_only { '#' } else { '█' };
    let mid_ch = if theme.ascii_only { '=' } else { '━' };
    let cap_ch = if theme.ascii_only { '.' } else { '▪' };
    let buf = frame.buffer_mut();

    for row in 0..h {
        let y = area.y + row as u16;
        let dist = mid.abs_diff(row);
        let ratio = dist as f32 / half_h as f32;

        for b in 0..n_bars {
            let val = analyzer.bars[b].clamp(0.0, 1.0);
            let peak = analyzer.bar_peaks[b].clamp(0.0, 1.0);
            let bar_steps = (val * half_h as f32).round() as usize;
            let peak_step = (peak * half_h as f32).round() as usize;

            let (ch, color) = if row == mid {
                if val > 0.02 {
                    (up_ch, theme.accent)
                } else {
                    (mid_ch, theme.muted)
                }
            } else if dist <= bar_steps && bar_steps > 0 {
                (up_ch, bar_color(ratio, theme))
            } else if peak > 0.05 && dist == peak_step {
                (cap_ch, theme.vu_peak)
            } else {
                (' ', theme.muted)
            };

            let fill_cols = if bar_w >= 2 { bar_w - 1 } else { 1 };
            let base_x = area.x + (left_pad + b * bar_w) as u16;
            for dx in 0..fill_cols {
                let x = base_x + dx as u16;
                if x < area.x + area.width {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_char(ch).set_fg(color);
                    }
                }
            }
        }
    }
}

fn render_retro_led(frame: &mut Frame<'_>, area: Rect, analyzer: &AudioAnalyzer, theme: &Theme) {
    let n_bars = (area.width as usize / 3).clamp(6, analyzer.bars.len().min(32));
    let has_footer = area.height >= 5;
    let chart_h = if has_footer {
        (area.height - 1) as usize
    } else {
        area.height as usize
    };
    let cell_w = (area.width as usize / n_bars).max(2);
    let total_w = n_bars * cell_w;
    let left_pad = (area.width as usize).saturating_sub(total_w) / 2;

    let led_on = if theme.ascii_only { '=' } else { '▀' };
    let led_dim = if theme.ascii_only { '.' } else { '·' };
    let led_peak = if theme.ascii_only { '#' } else { '█' };
    let buf = frame.buffer_mut();

    for row_top in 0..chart_h {
        let y = area.y + row_top as u16;
        let row_bot = chart_h - 1 - row_top;
        let ratio = (row_bot as f32 + 0.5) / chart_h as f32;

        for b in 0..n_bars {
            let val = analyzer.bars[b].clamp(0.0, 1.0);
            let peak = analyzer.bar_peaks[b].clamp(0.0, 1.0);
            let lit_rows = (val * chart_h as f32).round() as usize;
            let peak_row = ((peak * chart_h as f32).floor() as usize).min(chart_h - 1);

            let (ch, color) = if row_bot < lit_rows {
                (led_on, bar_color(ratio, theme))
            } else if peak > 0.05 && row_bot == peak_row {
                (led_peak, theme.vu_peak)
            } else {
                (led_dim, theme.muted)
            };

            let seg_len = (cell_w - 1).max(1);
            let base_x = area.x + (left_pad + b * cell_w) as u16;
            for dx in 0..seg_len {
                let x = base_x + dx as u16;
                if x < area.x + area.width {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_char(ch).set_fg(color);
                    }
                }
            }
        }
    }

    if has_footer {
        let labels = fit_freq_axis(area.width as usize);
        buf.set_stringn(
            area.x,
            area.y + chart_h as u16,
            labels,
            area.width as usize,
            Style::default().fg(theme.muted),
        );
    }
}

fn render_stereo_vu(frame: &mut Frame<'_>, area: Rect, analyzer: &AudioAnalyzer, theme: &Theme) {
    let w = area.width as usize;
    let h = area.height as usize;

    let label_w = 14usize; // e.g. "L  -12.4 dB  "
    let meter_w = w.saturating_sub(label_w + 1).max(8);

    let on_ch = if theme.ascii_only { '#' } else { '█' };
    let off_ch = if theme.ascii_only { '-' } else { '░' };
    let peak_ch = if theme.ascii_only { '|' } else { '┃' };
    let buf = frame.buffer_mut();

    let mut cur_y = area.y + u16::from(h >= 6);
    if (cur_y - area.y) as usize >= h {
        return;
    }

    let scale = build_db_scale_line(label_w - 2, meter_w);
    buf.set_stringn(area.x, cur_y, scale, w, Style::default().fg(theme.muted));
    cur_y += 1;

    let mut draw_h_bar = |y: u16, name: &str, level: f32, peak: f32, db: f32| {
        if (y - area.y) as usize >= h {
            return;
        }
        let lbl = format!("{name} {:>5.1}dB ", db.clamp(-60.0, 0.0));
        buf.set_stringn(
            area.x,
            y,
            &lbl,
            w,
            Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        );
        let bar_x0 = area.x + lbl.chars().count() as u16;
        let lit = (level * meter_w as f32).round() as usize;
        let peak_pos = ((peak * meter_w as f32).round() as usize).min(meter_w.saturating_sub(1));

        for i in 0..meter_w {
            let x = bar_x0 + i as u16;
            if x >= area.x + area.width {
                break;
            }
            let ratio = i as f32 / meter_w.max(1) as f32;
            let (ch, color) = if i < lit {
                (on_ch, bar_color(ratio, theme))
            } else if peak > 0.04 && i == peak_pos {
                (peak_ch, theme.vu_peak)
            } else {
                (off_ch, theme.muted)
            };
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.set_char(ch).set_fg(color);
            }
        }
    };

    draw_h_bar(
        cur_y,
        "L ",
        analyzer.vu_left,
        analyzer.peak_left,
        analyzer.db_left,
    );
    cur_y += 1;

    if h >= 5 {
        draw_h_bar(
            cur_y,
            "R ",
            analyzer.vu_right,
            analyzer.peak_right,
            analyzer.db_right,
        );
        cur_y += 1;
    }

    // Add dual vertical columns below if space permits
    let used = (cur_y - area.y) as usize;
    let remaining_h = h.saturating_sub(used + 1);
    if remaining_h >= 3 {
        cur_y += 1;
        let twin_ch = if theme.ascii_only { '#' } else { '█' };
        let dim_ch = if theme.ascii_only { '.' } else { '▒' };
        let bar_col_w = (meter_w / 4).clamp(4, 14);
        let lbl_col_w = label_w - 2;

        for r_top in 0..remaining_h {
            let y = cur_y + r_top as u16;
            if (y - area.y) as usize >= h {
                break;
            }
            let r_bot = remaining_h - 1 - r_top;
            let ratio = (r_bot as f32 + 0.5) / remaining_h as f32;
            let l_lit = r_bot < (analyzer.vu_left * remaining_h as f32).round() as usize;
            let r_lit = r_bot < (analyzer.vu_right * remaining_h as f32).round() as usize;
            let l_col = if l_lit {
                bar_color(ratio, theme)
            } else {
                theme.muted
            };
            let r_col = if r_lit {
                bar_color(ratio, theme)
            } else {
                theme.muted
            };

            let db_label = format!(
                "{:>width$}",
                format!("-{}dB ", ((1.0 - ratio) * 54.0).round() as i32),
                width = lbl_col_w
            );
            buf.set_stringn(area.x, y, &db_label, w, Style::default().fg(theme.muted));

            let l_x0 = area.x + lbl_col_w as u16;
            let l_ch = if l_lit { twin_ch } else { dim_ch };
            for dx in 0..bar_col_w {
                let x = l_x0 + dx as u16;
                if x < area.x + area.width {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_char(l_ch).set_fg(l_col);
                    }
                }
            }

            let r_x0 = l_x0 + bar_col_w as u16 + 3;
            let r_ch = if r_lit { twin_ch } else { dim_ch };
            for dx in 0..bar_col_w {
                let x = r_x0 + dx as u16;
                if x < area.x + area.width {
                    if let Some(cell) = buf.cell_mut((x, y)) {
                        cell.set_char(r_ch).set_fg(r_col);
                    }
                }
            }
        }
    }
}

fn render_waveform_mini_vu(
    frame: &mut Frame<'_>,
    area: Rect,
    analyzer: &AudioAnalyzer,
    theme: &Theme,
) {
    let mini_w = if area.width >= 26 { 10 } else { 0 };
    let wave_w = (area.width as usize).saturating_sub(mini_w);
    let h = area.height as usize;

    let mut lines = Vec::with_capacity(h);
    if theme.ascii_only {
        // Pure 7-bit ASCII oscilloscope + mini VU
        let mid = h / 2;
        for row in 0..h {
            let mut s = String::with_capacity(wave_w);
            for x in 0..wave_w {
                let idx = (x * analyzer.waveform.len()) / wave_w.max(1);
                let sample = analyzer.waveform.get(idx).copied().unwrap_or(0.0);
                let target_row = (((1.0 - sample) * 0.5) * (h - 1) as f32).round() as usize;
                if row == target_row {
                    s.push('*');
                } else if row == mid {
                    s.push('-');
                } else {
                    s.push(' ');
                }
            }
            let mut spans = vec![Span::styled(s, Style::default().fg(theme.primary))];
            if mini_w > 0 {
                let r_bot = h - 1 - row;
                let ratio = (r_bot as f32 + 0.5) / h.max(1) as f32;
                let l_lit = r_bot < (analyzer.vu_left * h as f32).round() as usize;
                let r_lit = r_bot < (analyzer.vu_right * h as f32).round() as usize;
                spans.push(Span::raw(" | "));
                spans.push(Span::styled(
                    if l_lit { "##" } else { ".." },
                    Style::default().fg(if l_lit {
                        bar_color(ratio, theme)
                    } else {
                        theme.muted
                    }),
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    if r_lit { "##" } else { ".." },
                    Style::default().fg(if r_lit {
                        bar_color(ratio, theme)
                    } else {
                        theme.muted
                    }),
                ));
            }
            lines.push(Line::from(spans));
        }
    } else {
        // High-resolution Unicode Braille oscilloscope (2x4 subpixels per cell)
        let dot_bits_left = [0x01u8, 0x02, 0x04, 0x40];
        let dot_bits_right = [0x08u8, 0x10, 0x20, 0x80];
        let sub_h = h * 4;

        for row in 0..h {
            let mut wave_str = String::with_capacity(wave_w);
            for col in 0..wave_w {
                let mut mask = 0u8;
                for sub_x in 0..2 {
                    let px = col * 2 + sub_x;
                    let idx = (px * analyzer.waveform.len()) / (wave_w * 2).max(1);
                    let sample = analyzer.waveform.get(idx).copied().unwrap_or(0.0);
                    let py = (((1.0 - sample) * 0.5) * (sub_h - 1) as f32).round() as usize;
                    let target_row = py / 4;
                    let sub_y = py % 4;
                    if target_row == row {
                        mask |= if sub_x == 0 {
                            dot_bits_left[sub_y]
                        } else {
                            dot_bits_right[sub_y]
                        };
                    }
                }
                // Faint center horizon line when idle
                if mask == 0 && row == h / 2 {
                    mask = 0x04 | 0x20;
                }
                let ch = char::from_u32(0x2800 + mask as u32).unwrap_or(' ');
                wave_str.push(ch);
            }

            let mut spans = vec![Span::styled(wave_str, Style::default().fg(theme.accent))];
            if mini_w > 0 {
                let r_bot = h - 1 - row;
                let ratio = (r_bot as f32 + 0.5) / h.max(1) as f32;
                let l_lit = r_bot < (analyzer.vu_left * h as f32).round() as usize;
                let r_lit = r_bot < (analyzer.vu_right * h as f32).round() as usize;
                spans.push(Span::styled(" │ ", Style::default().fg(theme.muted)));
                spans.push(Span::styled(
                    if l_lit { "██" } else { "░░" },
                    Style::default().fg(if l_lit {
                        bar_color(ratio, theme)
                    } else {
                        theme.muted
                    }),
                ));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(
                    if r_lit { "██" } else { "░░" },
                    Style::default().fg(if r_lit {
                        bar_color(ratio, theme)
                    } else {
                        theme.muted
                    }),
                ));
            }
            lines.push(Line::from(spans));
        }
    }

    frame.render_widget(Paragraph::new(lines), area);
}

fn render_eco_minimal(frame: &mut Frame<'_>, area: Rect, analyzer: &AudioAnalyzer, theme: &Theme) {
    let w = area.width as usize;
    let meter_w = w.saturating_sub(18).max(8);
    let on_ch = if theme.ascii_only { '=' } else { '━' };
    let off_ch = if theme.ascii_only { '-' } else { '─' };

    let make_row = |lbl: &str, lvl: f32, db: f32| -> Line<'static> {
        let lit = (lvl * meter_w as f32).round() as usize;
        let on_str: String = std::iter::repeat_n(on_ch, lit).collect();
        let off_str: String = std::iter::repeat_n(off_ch, meter_w.saturating_sub(lit)).collect();
        Line::from(vec![
            Span::styled(format!("{lbl} "), Style::default().fg(theme.primary)),
            Span::styled(on_str, Style::default().fg(bar_color(lvl, theme))),
            Span::styled(off_str, Style::default().fg(theme.muted)),
            Span::styled(
                format!(" {:>5.1}dB", db.clamp(-60.0, 0.0)),
                Style::default().fg(theme.muted),
            ),
        ])
    };

    let lines = vec![
        Line::from(Span::styled(
            "ECO MODE: FFT disabled (~6 FPS, minimal CPU)",
            Style::default().fg(theme.muted),
        )),
        make_row("L", analyzer.vu_left, analyzer.db_left),
        make_row("R", analyzer.vu_right, analyzer.db_right),
    ];

    frame.render_widget(Paragraph::new(lines), area);
}

fn fit_freq_axis(width: usize) -> String {
    if width >= 48 {
        let s = "45Hz       180Hz       700Hz       2.5kHz       10kHz+";
        let len = s.chars().count();
        if len < width {
            format!("{}{}", " ".repeat((width - len) / 2), s)
        } else {
            s.chars().take(width).collect()
        }
    } else if width >= 24 {
        "LOW        MID      HIGH".chars().take(width).collect()
    } else {
        "SPECTRUM".chars().take(width).collect()
    }
}

fn build_db_scale_line(pad_left: usize, meter_w: usize) -> String {
    let mut buf = vec![' '; pad_left + meter_w];
    let marks = [
        (0.0, "-54"),
        (0.33, "-36"),
        (0.66, "-18"),
        (0.85, "-6"),
        (0.96, "0dB"),
    ];
    for (pos, text) in marks {
        let x = pad_left + ((pos * meter_w.saturating_sub(1) as f32).round() as usize);
        for (j, ch) in text.chars().enumerate() {
            if x + j < buf.len() {
                buf[x + j] = ch;
            }
        }
    }
    buf.into_iter().collect()
}
