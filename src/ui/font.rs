use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum FontStyle {
    #[default]
    Block,
    ClassicAscii,
    Compact,
}

impl FontStyle {
    pub fn next(self) -> Self {
        match self {
            Self::Block => Self::ClassicAscii,
            Self::ClassicAscii => Self::Compact,
            Self::Compact => Self::Block,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Block => "BLOCK",
            Self::ClassicAscii => "ASCII",
            Self::Compact => "COMPACT",
        }
    }
}

/// Map Polish diacritics and common accented characters to clean ASCII equivalents
/// for bitmap font rendering.
pub fn normalize_glyph_char(c: char) -> char {
    match c {
        'ą' | 'Ą' => 'A',
        'ć' | 'Ć' => 'C',
        'ę' | 'Ę' => 'E',
        'ł' | 'Ł' => 'L',
        'ń' | 'Ń' => 'N',
        'ó' | 'Ó' => 'O',
        'ś' | 'Ś' => 'S',
        'ź' | 'Ź' | 'ż' | 'Ż' => 'Z',
        'á' | 'à' | 'â' | 'ä' => 'A',
        'é' | 'è' | 'ê' | 'ë' => 'E',
        'í' | 'ì' | 'î' | 'ï' => 'I',
        'ú' | 'ù' | 'û' | 'ü' => 'U',
        'ñ' => 'N',
        _ => c.to_ascii_uppercase(),
    }
}

fn block_glyph(c: char) -> [&'static str; 3] {
    match normalize_glyph_char(c) {
        'A' => ["█▀█", "█▀█", "▀ ▀"],
        'B' => ["█▀▄", "█▀▄", "▀▀ "],
        'C' => ["█▀▀", "█  ", "▀▀▀"],
        'D' => ["█▀▄", "█ █", "▀▀ "],
        'E' => ["█▀▀", "█▀ ", "▀▀▀"],
        'F' => ["█▀▀", "█▀ ", "▀  "],
        'G' => ["█▀▀", "█ █", "▀▀▀"],
        'H' => ["█ █", "█▀█", "▀ ▀"],
        'I' => ["▀█▀", " █ ", "▀▀▀"],
        'J' => ["  █", "  █", "▀▀ "],
        'K' => ["█ █", "█▀▄", "▀ ▀"],
        'L' => ["█  ", "█  ", "▀▀▀"],
        'M' => ["█▄█", "█ █", "▀ ▀"],
        'N' => ["█▀█", "█ █", "▀ ▀"],
        'O' => ["█▀█", "█ █", "▀▀▀"],
        'P' => ["█▀█", "█▀▀", "▀  "],
        'Q' => ["█▀█", "█ █", "▀▀▄"],
        'R' => ["█▀█", "█▀▄", "▀ ▀"],
        'S' => ["█▀▀", "▀▀█", "▀▀▀"],
        'T' => ["▀█▀", " █ ", " ▀ "],
        'U' => ["█ █", "█ █", "▀▀▀"],
        'V' => ["█ █", "█ █", " ▀ "],
        'W' => ["█ █", "█▄█", "▀ ▀"],
        'X' => ["█ █", " █ ", "▀ ▀"],
        'Y' => ["█ █", " ▀█", " ▀▀"],
        'Z' => ["▀▀█", " █ ", "▀▀▀"],
        '0' => ["█▀█", "█ █", "▀▀▀"],
        '1' => ["▄█ ", " █ ", "▀▀▀"],
        '2' => ["▀▀█", "█▀▀", "▀▀▀"],
        '3' => ["▀▀█", " ▀█", "▀▀▀"],
        '4' => ["█ █", "▀▀█", "  ▀"],
        '5' => ["█▀▀", "▀▀█", "▀▀▀"],
        '6' => ["█▀▀", "█▀█", "▀▀▀"],
        '7' => ["▀▀█", "  █", "  ▀"],
        '8' => ["█▀█", "█▀█", "▀▀▀"],
        '9' => ["█▀█", "▀▀█", "▀▀▀"],
        '-' => ["   ", "▀▀▀", "   "],
        ':' => ["   ", " ▀ ", " ▀ "],
        '.' => ["   ", "   ", " ▀ "],
        '/' => ["  ▄", " ▄▀", "▀  "],
        '!' => [" █ ", " █ ", " ▀ "],
        '?' => ["▀▀█", " ▄▀", " ▀ "],
        '&' => ["▄▀▄", "▄▀▄", "▀▀▄"],
        '+' => ["   ", "▄█▄", " ▀ "],
        '#' => ["█ █", "███", "▀ ▀"],
        '(' => [" ▄▀", " █ ", " ▀▄"],
        ')' => ["▀▄ ", " █ ", "▄▀ "],
        ' ' => ["  ", "  ", "  "],
        _ => ["   ", " ▀ ", "   "],
    }
}

fn ascii_glyph(c: char) -> [&'static str; 3] {
    match normalize_glyph_char(c) {
        'A' => ["/_\\", "|~|", "| |"],
        'B' => ["|_ ", "|_)", "|_)"],
        'C' => [" ,-", "|  ", " `-"],
        'D' => ["|_ ", "| \\", "|_/"],
        'E' => [" _ ", "|_ ", "|__"],
        'F' => [" _ ", "|_ ", "|  "],
        'G' => [" ,-", "| ~", " `-"],
        'H' => ["   ", "|_|", "| |"],
        'I' => ["___", " | ", "_|_"],
        'J' => ["  .", "  |", "\\_|"],
        'K' => ["   ", "|/ ", "|\\ "],
        'L' => ["   ", "|  ", "|__"],
        'M' => ["   ", "|\\/", "| |"],
        'N' => ["   ", "|\\|", "| |"],
        'O' => [" _ ", "| |", "|_|"],
        'P' => [" _ ", "|_)", "|  "],
        'Q' => [" _ ", "| |", "|_\\"],
        'R' => [" _ ", "|_)", "| \\"],
        'S' => [" _ ", "(_ ", "__)"],
        'T' => ["___", " | ", " | "],
        'U' => ["   ", "| |", "|_|"],
        'V' => ["   ", "\\ /", " V "],
        'W' => ["   ", "| |", "|^|"],
        'X' => ["   ", "\\ /", "/ \\"],
        'Y' => ["   ", "\\_/", " | "],
        'Z' => ["___", " / ", "/__"],
        '0' => [" _ ", "| |", "|_|"],
        '1' => ["   ", " /|", " _|_"],
        '2' => [" _ ", " _)", "/__"],
        '3' => [" _ ", " _)", "__)"],
        '4' => ["   ", "|_|", "  |"],
        '5' => [" _ ", "|_ ", "__)"],
        '6' => [" _ ", "|_ ", "|_)"],
        '7' => ["___", "  /", " / "],
        '8' => [" _ ", "(_)", "(_)"],
        '9' => [" _ ", "(_|", " _|"],
        '-' => ["   ", "---", "   "],
        ':' => ["   ", " . ", " . "],
        '.' => ["   ", "   ", " . "],
        '/' => ["  /", " / ", "/  "],
        '!' => [" | ", " | ", " . "],
        '?' => [" _ ", " ?)", " . "],
        '&' => [" _ ", "( )", "(_\\"],
        '+' => ["   ", "-+-", "   "],
        '#' => ["| |", "-+-", "| |"],
        '(' => [" / ", "|  ", " \\ "],
        ')' => [" \\ ", "  |", " / "],
        ' ' => ["  ", "  ", "  "],
        _ => ["   ", " * ", "   "],
    }
}

/// Render `text` into 3 lines using `style`, applying horizontal marquee scrolling when wider than `max_width`.
pub fn render_big_text(
    text: &str,
    style: FontStyle,
    max_width: usize,
    scroll_tick: usize,
) -> Vec<String> {
    if max_width == 0 {
        return vec![String::new()];
    }

    if style == FontStyle::Compact {
        let upper = text.trim();
        let line = marquee_slice(upper, max_width, scroll_tick);
        return vec![line];
    }

    let mut rows = [String::new(), String::new(), String::new()];
    let chars: Vec<char> = text.trim().chars().collect();
    if chars.is_empty() {
        return vec![String::new(), String::new(), String::new()];
    }

    for (idx, &ch) in chars.iter().enumerate() {
        let g = match style {
            FontStyle::Block => block_glyph(ch),
            FontStyle::ClassicAscii => ascii_glyph(ch),
            FontStyle::Compact => unreachable!(),
        };
        if idx > 0 {
            rows[0].push(' ');
            rows[1].push(' ');
            rows[2].push(' ');
        }
        rows[0].push_str(g[0]);
        rows[1].push_str(g[1]);
        rows[2].push_str(g[2]);
    }

    let full_char_len = rows[0].chars().count();
    if full_char_len <= max_width {
        return rows.to_vec();
    }

    // Scroll all 3 rows identically in char coordinates
    let padded: Vec<String> = rows.iter().map(|r| format!("{r}   ***   {r}")).collect();
    let cycle = full_char_len + 9;
    let offset = (scroll_tick / 2) % cycle;

    padded
        .into_iter()
        .map(|row| row.chars().skip(offset).take(max_width).collect())
        .collect()
}

pub fn marquee_slice(text: &str, max_width: usize, tick: usize) -> String {
    if max_width == 0 {
        return String::new();
    }
    let char_count = text.chars().count();
    if char_count <= max_width {
        return text.to_string();
    }
    let padded = format!("{text}   •   {text}");
    let cycle = char_count + 7;
    let offset = (tick / 3) % cycle;
    padded.chars().skip(offset).take(max_width).collect()
}
