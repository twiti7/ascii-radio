use ascii_radio::audio::analyzer::AudioAnalyzer;
use ascii_radio::audio::engine::PlaybackState;
use ascii_radio::audio::eq::{EqConfig, EqPreset};
use ascii_radio::audio::output::AudioDiagnostics;
use ascii_radio::stations::Station;
use ascii_radio::ui::font::{marquee_slice, render_big_text, FontStyle};
use ascii_radio::ui::theme::{Theme, ThemeKind};
use ascii_radio::ui::visualizer::VisualizerMode;
use ascii_radio::ui::{
    render_app, ActiveModal, InputField, StationFormState, StationListRow, TextFieldState,
    UiSnapshot,
};
use ratatui::backend::TestBackend;
use ratatui::widgets::ListState;
use ratatui::Terminal;

#[test]
fn analog_vu_tracks_channels_and_renders_in_both_character_sets() {
    use ascii_radio::ui::visualizer::render_visualizer;
    assert_eq!(VisualizerMode::StereoVu.next(), VisualizerMode::AnalogVu);
    assert!(!VisualizerMode::AnalogVu.needs_fft());
    let mut a = AudioAnalyzer::new(48000);
    let input = [0.5, 0.0].repeat(4096);
    for _ in 0..10 {
        a.process_stereo_slice(&input, false, 8, 0.03);
    }
    assert!((a.analog_rms[0] - 0.495).abs() < 0.001);
    assert_eq!(a.analog_rms[1], 0.0);
    for (w, h) in [(6, 3), (36, 12), (48, 7), (84, 11)] {
        for ascii in [true, false] {
            let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
            let theme = Theme::from_kind(ThemeKind::RetroAmber, ascii);
            term.draw(|f| render_visualizer(f, f.area(), VisualizerMode::AnalogVu, &a, &theme))
                .unwrap();
            let output = term
                .backend()
                .buffer()
                .content
                .chunks(w as usize)
                .map(|row| row.iter().map(|c| c.symbol()).collect::<String>())
                .collect::<Vec<_>>()
                .join("\n");
            assert!(output.contains('L') && output.contains('R'));
            if ascii {
                assert!(output.is_ascii());
            }
            if w >= 48 {
                assert!(output.contains("-6.1 dBFS"));
                assert!(output.contains("-36"));
            }
        }
    }
}

#[test]
fn test_render_big_text_and_polish_diacritics() {
    let rows = render_big_text("Łódź 357", FontStyle::Block, 80, 0);
    assert_eq!(rows.len(), 3);
    assert!(!rows[0].is_empty());

    let ascii_rows = render_big_text("RADIO", FontStyle::ClassicAscii, 80, 0);
    assert_eq!(ascii_rows.len(), 3);
    assert!(ascii_rows.iter().all(|r| r.is_ascii()));

    // UTF-8 safe marquee truncation
    let scrolled = marquee_slice("Zażółć gęślą jaźń - Test Track", 12, 5);
    assert_eq!(scrolled.chars().count(), 12);
}

#[test]
fn test_render_app_all_visualizers_themes_and_modals() {
    let stations = vec![Station {
        name: "Radio 357".to_string(),
        url: "https://stream.radio357.pl/".to_string(),
        country: "Poland".to_string(),
        genre: "Eclectic".to_string(),
        format: "MP3".to_string(),
        favorite: true,
    }];
    let filtered_indices = vec![0];
    let list_rows = vec![
        StationListRow::Header {
            country: "Poland".to_string(),
            count: 1,
        },
        StationListRow::Station(0),
    ];

    let mut analyzer = AudioAnalyzer::new(44_100);
    let sine: Vec<f32> = (0..1024)
        .flat_map(|i| {
            let s = 0.6 * (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / 44_100.0).sin();
            [s, s]
        })
        .collect();
    for _ in 0..4 {
        analyzer.process_stereo_slice(&sine, true, 16, 0.033);
    }

    let vis_modes = [
        VisualizerMode::SpectrumBars,
        VisualizerMode::StereoVu,
        VisualizerMode::AnalogVu,
        VisualizerMode::MirrorBars,
        VisualizerMode::RetroLed,
        VisualizerMode::WaveformMiniVu,
        VisualizerMode::EcoMinimal,
    ];
    let theme_kinds = [
        ThemeKind::CyberNeon,
        ThemeKind::RetroAmber,
        ThemeKind::MatrixGreen,
        ThemeKind::Synthwave,
        ThemeKind::ClassicMono,
    ];
    let modals = [
        ActiveModal::None,
        ActiveModal::Help,
        ActiveModal::Equalizer { selected_band: 3 },
        ActiveModal::ConfirmDelete {
            index: 0,
            name: "Radio 357".to_string(),
        },
        ActiveModal::StationForm(StationFormState {
            editing_index: Some(0),
            active_field: InputField::Url,
            url: TextFieldState::new("https://stream.radio357.pl/"),
            name: TextFieldState::new("Radio 357"),
            country: TextFieldState::new("Poland"),
            genre: TextFieldState::new("Eclectic"),
            error: None,
        }),
    ];

    for (w, h) in [(120, 35), (48, 14)] {
        for vis_mode in vis_modes {
            for theme_kind in theme_kinds {
                for ascii_only in [false, true] {
                    let backend = TestBackend::new(w, h);
                    let mut terminal = Terminal::new(backend).unwrap();
                    let mut list_state = ListState::default();
                    let snap = UiSnapshot {
                        stations: &stations,
                        filtered_indices: &filtered_indices,
                        list_rows: &list_rows,
                        selected_row_index: Some(1),
                        country_filter: None,
                        playing_index: Some(0),
                        state: PlaybackState::Playing,
                        track_title: "Artist - Track",
                        icy_genre: "Eclectic",
                        codec_info: "MP3",
                        sample_rate: 44_100,
                        channels: 2,
                        bitrate_kbps: Some(128),
                        output_format_label: "48.0kHz F32 2ch",
                        elapsed_secs: 42,
                        volume: 1.0,
                        muted: false,
                        search_active: false,
                        search_query: "",
                        vis_mode,
                        font_style: if ascii_only {
                            FontStyle::ClassicAscii
                        } else {
                            FontStyle::Block
                        },
                        eq_config: EqConfig {
                            preset: EqPreset::Warm,
                            custom_bands: [0.0; 7],
                            loudness: true,
                        },
                        theme: Theme::from_kind(theme_kind, ascii_only),
                        analyzer: &analyzer,
                        tick: 7,
                        modal: &ActiveModal::None,
                        save_error: None,
                        diagnostics: None,
                        status_toast: Some("Playing"),
                        last_error: None,
                    };
                    let mut geo = Default::default();
                    terminal
                        .draw(|frame| {
                            geo = render_app(frame, &snap, &mut list_state);
                        })
                        .unwrap();
                    assert!(geo.station_list_inner.width > 0);
                    assert!(geo.visualizer_inner.width > 0);
                    if geo.visualizer_inner.width >= 6
                        && geo.visualizer_inner.height >= 3
                        && matches!(
                            vis_mode,
                            VisualizerMode::SpectrumBars
                                | VisualizerMode::MirrorBars
                                | VisualizerMode::RetroLed
                                | VisualizerMode::StereoVu
                                | VisualizerMode::AnalogVu
                        )
                    {
                        let buf = terminal.backend().buffer();
                        let mut has_non_blank = false;
                        for y in geo.visualizer_inner.y
                            ..geo.visualizer_inner.y + geo.visualizer_inner.height
                        {
                            for x in geo.visualizer_inner.x
                                ..geo.visualizer_inner.x + geo.visualizer_inner.width
                            {
                                if buf.cell((x, y)).is_some_and(|c| c.symbol() != " ") {
                                    has_non_blank = true;
                                    break;
                                }
                            }
                            if has_non_blank {
                                break;
                            }
                        }
                        assert!(
                            has_non_blank,
                            "expected non-blank visualizer cells for {vis_mode:?}"
                        );
                    }
                }
            }
        }

        for modal in &modals {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            let mut list_state = ListState::default();
            let mut snap = UiSnapshot {
                stations: &stations,
                filtered_indices: &filtered_indices,
                list_rows: &list_rows,
                selected_row_index: Some(1),
                country_filter: None,
                playing_index: None,
                state: PlaybackState::Stopped,
                track_title: "",
                icy_genre: "",
                codec_info: "",
                sample_rate: 44_100,
                channels: 2,
                bitrate_kbps: None,
                output_format_label: "48.0kHz F32 2ch",
                elapsed_secs: 0,
                volume: 1.0,
                muted: false,
                search_active: false,
                search_query: "",
                vis_mode: VisualizerMode::SpectrumBars,
                font_style: FontStyle::Block,
                eq_config: EqConfig::default(),
                theme: Theme::from_kind(ThemeKind::CyberNeon, false),
                analyzer: &analyzer,
                tick: 0,
                modal,
                save_error: None,
                diagnostics: None,
                status_toast: None,
                last_error: None,
            };
            terminal
                .draw(|frame| {
                    let _ = render_app(frame, &snap, &mut list_state);
                })
                .unwrap();
            if matches!(modal, ActiveModal::None) {
                for buffered_percent in [Some(0), Some(90), Some(100), None] {
                    snap.diagnostics = Some(AudioDiagnostics {
                        buffered_percent,
                        ..Default::default()
                    });
                    terminal
                        .draw(|frame| {
                            render_app(frame, &snap, &mut list_state);
                        })
                        .unwrap();
                    let footer: String = terminal
                        .backend()
                        .buffer()
                        .content
                        .chunks_exact(w as usize)
                        .next_back()
                        .unwrap()
                        .iter()
                        .map(|cell| cell.symbol())
                        .collect();
                    assert_eq!(
                        footer.find("| Underruns"),
                        Some(" Buffer 100% ".len()),
                        "{footer}"
                    );
                }
            }
        }
    }
}
