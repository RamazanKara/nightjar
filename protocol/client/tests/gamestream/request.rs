//! Keep the complete request line (including parameter order and escapes) and headers.
//! Only the ephemeral listener port, request UUID and fresh pairing values vary.

pub fn head(raw: &str, port: u16) -> String {
    let mut text = raw.replace(
        &format!("Host: 127.0.0.1:{port}\r\n"),
        "Host: 127.0.0.1:[port]\r\n",
    );
    for name in [
        "uuid",
        "salt",
        "clientchallenge",
        "serverchallengeresp",
        "clientpairingsecret",
    ] {
        let marker = format!("&{name}=");
        let Some((_, tail)) = text.split_once(&marker) else {
            continue;
        };
        let value = tail.split(['&', ' ']).next().unwrap();
        let start = text.len() - tail.len();
        let label = if name == "uuid" {
            assert_eq!(value.len(), 36);
            assert_eq!(value.as_bytes()[14], b'4');
            assert!(
                value
                    .bytes()
                    .enumerate()
                    .all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_hexdigit() && !b.is_ascii_uppercase()
                    })
            );
            "[uuid]".into()
        } else {
            assert!(
                value
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_lowercase())
            );
            format!("[{} hex digits]", value.len())
        };
        text.replace_range(start..start + value.len(), &label);
    }
    text.replace('\\', "\\\\").replace('\r', "\\r")
}
