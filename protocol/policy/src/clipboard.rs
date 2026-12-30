//! What **Send clipboard** and **Get clipboard** move when a copy holds both text and a picture.

/// Whether a copy that may also hold a picture goes to the other side as `text`. Spreadsheet cells come with a
/// picture of themselves, and it is the cells that were copied. A picture copied in a browser has only its link
/// for text, and stays the picture.
#[must_use]
pub fn goes_as_text(text: &str) -> bool {
    let text = text.trim();
    let link = !text.contains(char::is_whitespace)
        && (text.contains("://") || text.starts_with("data:") || text.starts_with("blob:"));
    !text.is_empty() && !link
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_cells_go_as_text_and_a_browsers_picture_as_the_picture() {
        for text in ["Name\tScore\r\n", "3", "see https://a.example/ and more"] {
            assert!(goes_as_text(text), "{text:?}");
        }
        for text in [
            "",
            " \r\n",
            "https://a.example/b.png\r\n",
            "data:image/png;base64,AA",
        ] {
            assert!(!goes_as_text(text), "{text:?}");
        }
    }
}
