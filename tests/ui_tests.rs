use ascii_radio::ui::font::{marquee_slice, render_big_text, FontStyle};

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
