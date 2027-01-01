//! The AMF diagnostic line sent to the host and client logs.

pub(super) fn description(
    path: Option<&std::path::Path>,
    file: Option<[u16; 4]>,
    runtime: Option<u64>,
) -> String {
    // A bare four-part version looks like an IPv4 address to support log cleaners.
    let version = |parts: Option<[u16; 4]>| {
        parts
            .map(|[a, b, c, d]| format!("v{a}.{b}.{c}.{d}"))
            .unwrap_or_else(|| "unknown".into())
    };
    let path = path.unwrap_or(std::path::Path::new("unknown")).display();
    let file = version(file);
    let version = version(runtime.map(|v| {
        [
            (v >> 48) as u16,
            (v >> 32) as u16,
            (v >> 16) as u16,
            v as u16,
        ]
    }));
    format!("AMF runtime path={path} file_version={file} amf_version={version}")
}
