//! Setting text that has less room than it needs.

use std::sync::Arc;

use egui::text::{Galley, LayoutJob};

use super::*;

/// Lays out `job`, whose text is all in one format. What does not fit its rows ends after a whole word, with
/// a "…" in place of the rest.
pub(in crate::ui) fn cut_after_a_word(ui: &Ui, job: LayoutJob) -> Arc<Galley> {
    let galley = ui.painter().layout_job(job.clone());
    if !galley.elided {
        return galley;
    }
    // One glyph for every character, the last of them the "…".
    let glyphs: usize = galley
        .rows
        .iter()
        .map(|row| row.glyphs.len() + usize::from(row.ends_with_newline))
        .sum();
    let mut places = job.text.char_indices();
    let Some(end) = places
        .nth(glyphs.saturating_sub(1))
        .and_then(|(at, _)| end_of_words(&job.text, at))
    else {
        return galley;
    };
    let words = format!("{}\u{2026}", &job.text[..end]);
    let mut short = LayoutJob::single_section(words, job.sections[0].format.clone());
    short.wrap = job.wrap;
    ui.painter().layout_job(short)
}

/// `font`, down to six sevenths of its size where a plugin's wider face leaves `words` too long for `width`.
/// Nightjar's own look keeps the size: its words were measured for their places.
pub(in crate::ui) fn fitting(
    ui: &Ui,
    words: &str,
    mut font: egui::FontId,
    width: f32,
) -> egui::FontId {
    if crate::theme::plugin::active().is_some() {
        let wanted = chrome::measure(ui, words, font.clone());
        if wanted > width {
            font.size *= (width / wanted * 0.995).max(6.0 / 7.0);
        }
    }
    font
}

/// The width of the longest piece of `words` that a line break cannot divide.
pub(in crate::ui) fn longest_word(ui: &Ui, words: &str, font: &egui::FontId) -> f32 {
    // Chinese, Japanese and Korean break between any two characters.
    words
        .split(|c: char| c.is_whitespace() || c >= '\u{2E80}')
        .map(|word| {
            ui.painter()
                .layout_no_wrap(word.to_owned(), font.clone(), Color32::PLACEHOLDER)
                .size()
                .x
        })
        .fold(0.0, f32::max)
}

/// Where the last word of `text` that is whole before `at` ends, without a comma or dash after it. None where
/// that would leave little of the text: a script that has no spaces, or a very long word.
fn end_of_words(text: &str, at: usize) -> Option<usize> {
    let shown = &text[..at];
    let whole = if text[at..].starts_with(char::is_whitespace) {
        shown
    } else {
        &shown[..shown.rfind(char::is_whitespace)?]
    };
    let loose = |c: char| c.is_whitespace() || ",;:.(&-\u{2013}\u{2014}".contains(c);
    let end = whole.trim_end_matches(loose).len();
    (2 * end >= at).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_after_a_whole_word() {
        let text = "Forge alliances, master the glider \u{2013} and uncover the ruins.";
        for (until, kept) in [
            (
                "Forge alliances, master the gli",
                "Forge alliances, master the",
            ),
            (
                "Forge alliances, master the glider",
                "Forge alliances, master the glider",
            ),
            ("Forge alliances, mas", "Forge alliances"),
            (
                "Forge alliances, master the glider \u{2013} a",
                "Forge alliances, master the glider",
            ),
        ] {
            let end = end_of_words(text, until.len()).expect("words");
            assert_eq!(&text[..end], kept);
        }
    }

    #[test]
    fn a_script_without_spaces_is_cut_where_it_is_full() {
        let text =
            "\u{53e4}\u{4ee3}\u{306e}\u{57ce}\u{585e}\u{3092}\u{63a2}\u{7d22}\u{3059}\u{308b}";
        assert_eq!(end_of_words(text, 15), None);
        assert_eq!(
            end_of_words("A \u{53e4}\u{4ee3}\u{306e}\u{57ce}\u{585e}", 14),
            None
        );
    }
}
