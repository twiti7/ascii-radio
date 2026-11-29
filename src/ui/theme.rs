use ratatui::style::Color;
use ratatui::widgets::BorderType;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeKind {
    #[default]
    CyberNeon,
    RetroAmber,
    MatrixGreen,
    Synthwave,
    ClassicMono,
}

impl ThemeKind {
    pub fn next(self) -> Self {
        match self {
            Self::CyberNeon => Self::RetroAmber,
            Self::RetroAmber => Self::MatrixGreen,
            Self::MatrixGreen => Self::Synthwave,
            Self::Synthwave => Self::ClassicMono,
            Self::ClassicMono => Self::CyberNeon,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::CyberNeon => "Cyber Neon",
            Self::RetroAmber => "Retro Amber",
            Self::MatrixGreen => "Matrix Green",
            Self::Synthwave => "Synthwave",
            Self::ClassicMono => "Classic Mono",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub kind: ThemeKind,
    pub ascii_only: bool,
    pub primary: Color,
    pub secondary: Color,
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub highlight_bg: Color,
    pub highlight_fg: Color,
    pub vu_low: Color,
    pub vu_mid: Color,
    pub vu_high: Color,
    pub vu_peak: Color,
    pub live_badge: Color,
    pub warn_badge: Color,
    pub err_badge: Color,
}

impl Theme {
    pub fn from_kind(kind: ThemeKind, ascii_only: bool) -> Self {
        match kind {
            ThemeKind::CyberNeon => Self {
                kind,
                ascii_only,
                primary: Color::Cyan,
                secondary: Color::Magenta,
                accent: Color::LightCyan,
                text: Color::White,
                muted: Color::DarkGray,
                highlight_bg: Color::Rgb(24, 52, 74),
                highlight_fg: Color::LightCyan,
                vu_low: Color::Green,
                vu_mid: Color::Yellow,
                vu_high: Color::Red,
                vu_peak: Color::LightMagenta,
                live_badge: Color::LightGreen,
                warn_badge: Color::Yellow,
                err_badge: Color::LightRed,
            },
            ThemeKind::RetroAmber => Self {
                kind,
                ascii_only,
                primary: Color::Rgb(255, 176, 0),
                secondary: Color::Rgb(255, 115, 0),
                accent: Color::Yellow,
                text: Color::Rgb(255, 215, 130),
                muted: Color::Rgb(135, 95, 35),
                highlight_bg: Color::Rgb(68, 42, 8),
                highlight_fg: Color::Yellow,
                vu_low: Color::Rgb(255, 176, 0),
                vu_mid: Color::Rgb(255, 120, 0),
                vu_high: Color::Red,
                vu_peak: Color::White,
                live_badge: Color::Yellow,
                warn_badge: Color::Rgb(255, 140, 0),
                err_badge: Color::LightRed,
            },
            ThemeKind::MatrixGreen => Self {
                kind,
                ascii_only,
                primary: Color::Green,
                secondary: Color::LightGreen,
                accent: Color::LightGreen,
                text: Color::Rgb(195, 255, 195),
                muted: Color::Rgb(55, 115, 55),
                highlight_bg: Color::Rgb(16, 56, 20),
                highlight_fg: Color::LightGreen,
                vu_low: Color::Green,
                vu_mid: Color::LightGreen,
                vu_high: Color::Yellow,
                vu_peak: Color::White,
                live_badge: Color::LightGreen,
                warn_badge: Color::Yellow,
                err_badge: Color::LightRed,
            },
            ThemeKind::Synthwave => Self {
                kind,
                ascii_only,
                primary: Color::LightMagenta,
                secondary: Color::Cyan,
                accent: Color::Rgb(255, 110, 199),
                text: Color::White,
                muted: Color::Rgb(140, 100, 175),
                highlight_bg: Color::Rgb(65, 24, 88),
                highlight_fg: Color::LightCyan,
                vu_low: Color::Cyan,
                vu_mid: Color::LightMagenta,
                vu_high: Color::Rgb(255, 95, 110),
                vu_peak: Color::Yellow,
                live_badge: Color::Cyan,
                warn_badge: Color::Yellow,
                err_badge: Color::LightRed,
            },
            ThemeKind::ClassicMono => Self {
                kind,
                ascii_only,
                primary: Color::White,
                secondary: Color::Gray,
                accent: Color::White,
                text: Color::White,
                muted: Color::DarkGray,
                highlight_bg: Color::DarkGray,
                highlight_fg: Color::White,
                vu_low: Color::Gray,
                vu_mid: Color::White,
                vu_high: Color::White,
                vu_peak: Color::White,
                live_badge: Color::White,
                warn_badge: Color::Gray,
                err_badge: Color::White,
            },
        }
    }

    pub fn border_type(&self) -> BorderType {
        if self.ascii_only {
            BorderType::Plain
        } else {
            BorderType::Rounded
        }
    }
}
