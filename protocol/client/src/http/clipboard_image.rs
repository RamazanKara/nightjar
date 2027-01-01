//! The image clipboard: `type=png` on `/actions/clipboard`, beside the text form and with its
//! permissions (`docs/native-api.md`, "Image clipboard"). Gate it on `Feature::ImageClipboard`.
//!
//! Only PNGs travel. Before one is sent, and after one arrives, its signature and header are
//! checked against the host's limits, so an image the host would refuse fails here, by name,
//! before a byte moves, and a body that is no PNG never reaches the device's clipboard. The
//! route answers with the status alone; each one the host documents has its own error.

use super::transport::{self, Request, Timeouts, Upload};
use super::{Error, LONG_CONNECT_TIMEOUT, TransferCancel};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// The most bytes an image may have: the top of the host's `clipboard_image_max_mb` (1 to 64,
/// 16 by default). A host set lower answers 413, [`ImageClipboardError::TooLarge`].
pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// The widest and tallest image the host decodes.
pub const MAX_IMAGE_SIDE: u32 = 16384;
/// The most pixels the host decodes: 32 megapixels.
pub const MAX_IMAGE_PIXELS: u64 = 1 << 25;
pub const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// 64 MiB over a slow link takes a while; the host answers within this once it has the body.
const IMAGE_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Why the image clipboard gave no image or took none.
#[derive(Debug)]
pub enum ImageClipboardError {
    /// Over the byte or pixel limits: found here, or the host's 413 (its own byte limit may be
    /// lower than [`MAX_CLIPBOARD_IMAGE_BYTES`]).
    TooLarge(String),
    /// Not a PNG, or a PNG whose header is broken: found here, or the host's 400.
    NotPng(String),
    /// 415: the host can't convert the image on its clipboard, or decode the one sent.
    Unsupported,
    /// 403: the image clipboard is off on the host, the device lacks the clipboard permission,
    /// or it has no stream of its own (or only a background one).
    Forbidden,
    Host(Error),
}

impl std::fmt::Display for ImageClipboardError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImageClipboardError::TooLarge(why) => write!(f, "the image is too large: {why}"),
            ImageClipboardError::NotPng(why) => write!(f, "not a PNG image: {why}"),
            ImageClipboardError::Unsupported => f.write_str("the PC can't convert this image"),
            ImageClipboardError::Forbidden => {
                f.write_str("the PC refused its clipboard to this device")
            }
            ImageClipboardError::Host(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ImageClipboardError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ImageClipboardError::Host(e) => Some(e),
            _ => None,
        }
    }
}

impl From<Error> for ImageClipboardError {
    fn from(e: Error) -> Self {
        ImageClipboardError::Host(e)
    }
}

/// The width and height a PNG's header gives, once its signature, its first chunk (IHDR, 13
/// bytes) and the host's limits check out. Nothing is decoded.
pub fn png_size(png: &[u8]) -> Result<(u32, u32), ImageClipboardError> {
    if png.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(ImageClipboardError::TooLarge(format!(
            "{} bytes, over {MAX_CLIPBOARD_IMAGE_BYTES}",
            png.len()
        )));
    }
    if !png.starts_with(PNG_SIGNATURE) {
        return Err(ImageClipboardError::NotPng("no PNG signature".into()));
    }
    let header = png
        .get(8..24)
        .filter(|chunk| chunk[..8] == *b"\0\0\0\x0dIHDR")
        .ok_or_else(|| ImageClipboardError::NotPng("no IHDR header".into()))?;
    let width = u32::from_be_bytes(header[8..12].try_into().unwrap());
    let height = u32::from_be_bytes(header[12..16].try_into().unwrap());
    if width == 0 || height == 0 {
        return Err(ImageClipboardError::NotPng(format!(
            "an empty {width}x{height} image"
        )));
    }
    if width > MAX_IMAGE_SIDE
        || height > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(ImageClipboardError::TooLarge(format!(
            "{width}x{height}, over {MAX_IMAGE_SIDE} a side or {MAX_IMAGE_PIXELS} pixels"
        )));
    }
    Ok((width, height))
}

/// The error a non-2xx status of the route stands for.
fn refused(status: u16, reason: String) -> ImageClipboardError {
    match status {
        400 => ImageClipboardError::NotPng("the PC could not read it".into()),
        403 => ImageClipboardError::Forbidden,
        413 => ImageClipboardError::TooLarge("over the PC's limit".into()),
        415 => ImageClipboardError::Unsupported,
        code => ImageClipboardError::Host(Error::Status {
            code: i32::from(code),
            message: reason,
        }),
    }
}

/// A GET's answer: `None` for 404 (no image on the PC's clipboard), else a checked PNG.
fn read_answer(response: transport::Response) -> Result<Option<Vec<u8>>, ImageClipboardError> {
    match response.status {
        404 => return Ok(None),
        200 => {}
        status => return Err(refused(status, response.reason)),
    }
    let png = response.content_type.as_deref().is_some_and(|mime| {
        mime.split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .eq_ignore_ascii_case("image/png")
    });
    if !png {
        return Err(Error::Malformed(format!(
            "the PC sent {:?} for a clipboard image",
            response.content_type.unwrap_or_default()
        ))
        .into());
    }
    png_size(&response.body)?;
    Ok(Some(response.body))
}

/// A POST's answer: 200 with an empty body.
fn write_answer(response: transport::Response) -> Result<(), ImageClipboardError> {
    match response.status {
        200 if response.body.is_empty() => Ok(()),
        200 => Err(Error::Malformed("the PC did not accept the clipboard image".into()).into()),
        status => Err(refused(status, response.reason)),
    }
}

/// Validates an out-of-band clipboard blob id using the same safe-ID rule as `BlobRef::is_valid()`.
fn validate_clipboard_blob_id(id: &str) -> Result<(), ImageClipboardError> {
    if !rubylight_protocol::clipboard_sync::is_safe_id(id, 1, 128) {
        return Err(Error::Malformed("invalid clipboard blob id".into()).into());
    }
    Ok(())
}

/// Runs one transfer that `stop` ends at once with [`Error::Cancelled`]: a newer copy never
/// waits behind an older one.
fn stoppable<T>(
    stop: &TransferCancel,
    transfer: impl FnOnce(&transport::Cancel) -> Result<T, Error>,
) -> Result<T, Error> {
    let cancel = Arc::new(transport::Cancel::default());
    let hook = stop.register_hook(Arc::new({
        let cancel = cancel.clone();
        move || cancel.cancel()
    }))?;
    let result = transfer(&cancel);
    stop.unregister_hook(hook);
    result
}

impl<P> crate::http::Client<P> {
    fn clipboard_image_request(&self, png: Option<&[u8]>) -> Result<transport::Response, Error> {
        let target = self.url_target("actions/clipboard", Some("type=png"));
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: MAX_CLIPBOARD_IMAGE_BYTES + 1,
        };
        let Some(png) = png else {
            return transport::get_while_moving(&request, &self.cancel, &Default::default());
        };
        // Streamed like a file: a host that refuses the image (413, 403) before reading it
        // closes the connection, and its answer, not the failed write, is what comes back.
        let upload = Upload {
            reader: &mut &png[..],
            length: png.len() as u64,
            content_type: "image/png",
            method: "POST",
        };
        transport::upload(
            &request,
            &self.cancel,
            upload,
            &mut |_, _| {},
            &Default::default(),
        )
    }

    /// The image on the PC's clipboard as a PNG, or `None` while it holds no image.
    pub fn clipboard_image(&self) -> Result<Option<Vec<u8>>, ImageClipboardError> {
        read_answer(self.clipboard_image_request(None)?)
    }

    /// Puts `png` on the PC's clipboard. It is checked against the host's limits first.
    pub fn send_clipboard_image(&self, png: &[u8]) -> Result<(), ImageClipboardError> {
        png_size(png)?;
        write_answer(self.clipboard_image_request(Some(png))?)
    }

    /// Uploads an out-of-band clipboard blob (`POST /api/v1/clipboard/blob`) and returns its
    /// [`rubylight_protocol::clipboard_sync::BlobRef`] for `KIND_REF = 3`. `stop` ends it at
    /// once, as it does the other transfers of clipboard sync.
    pub fn upload_clipboard_blob(
        &self,
        mime: &'static str,
        data: &[u8],
        stop: &TransferCancel,
    ) -> Result<rubylight_protocol::clipboard_sync::BlobRef, ImageClipboardError> {
        if mime == rubylight_protocol::clipboard_sync::MIME_PNG {
            png_size(data)?;
        }
        let target = self.url_target("api/v1/clipboard/blob", None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: 4096,
        };
        let upload = Upload {
            reader: &mut &data[..],
            length: data.len() as u64,
            content_type: mime,
            method: "POST",
        };
        let resp = stoppable(stop, |cancel| {
            transport::upload(&request, &self.cancel, upload, &mut |_, _| {}, cancel)
        })?;
        if resp.status != 200 {
            return Err(refused(resp.status, resp.reason));
        }
        rubylight_protocol::clipboard_sync::BlobRef::decode_json(&resp.body)
            .ok_or_else(|| Error::Malformed("malformed clipboard blob response".into()).into())
    }

    /// Downloads an out-of-band clipboard blob (`GET /api/v1/clipboard/blob/{id}`).
    pub fn download_clipboard_blob(
        &self,
        id: &str,
        stop: &TransferCancel,
    ) -> Result<(String, Vec<u8>), ImageClipboardError> {
        validate_clipboard_blob_id(id)?;
        let path = format!("api/v1/clipboard/blob/{id}");
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: MAX_CLIPBOARD_IMAGE_BYTES + 1,
        };
        let resp = stoppable(stop, |cancel| {
            transport::get_while_moving(&request, &self.cancel, cancel)
        })?;
        if resp.status != 200 {
            return Err(refused(resp.status, resp.reason));
        }
        let mime = resp
            .content_type
            .as_deref()
            .and_then(|ct| ct.split(';').next())
            .map(str::trim)
            .unwrap_or(rubylight_protocol::clipboard_sync::MIME_PNG)
            .to_ascii_lowercase();
        if mime == rubylight_protocol::clipboard_sync::MIME_PNG {
            png_size(&resp.body)?;
        }
        Ok((mime, resp.body))
    }

    /// Streams one file from a host clipboard file offer (`GET /api/v1/file-transfer/{offer_id}/{index}`)
    /// in bounded 4 MiB `Range` requests directly into `sink`, avoiding both 64 MiB single-request
    /// limits and large RAM allocations for multi-hundred-MiB clipboard files.
    pub fn download_clipboard_file_to_writer(
        &self,
        offer_id: &str,
        index: usize,
        expected_size: u64,
        sink: &mut dyn Write,
        stop: &TransferCancel,
    ) -> Result<u64, ImageClipboardError> {
        const CHUNK: usize = 4 * 1024 * 1024;
        if !rubylight_protocol::clipboard_sync::is_hex_id(offer_id, 16, 128) {
            return Err(Error::Malformed("invalid file offer id".into()).into());
        }
        if expected_size > rubylight_protocol::clipboard_sync::MAX_CLIPBOARD_FILE_TOTAL_BYTES {
            return Err(ImageClipboardError::TooLarge(format!(
                "{expected_size} bytes, over {}",
                rubylight_protocol::clipboard_sync::MAX_CLIPBOARD_FILE_TOTAL_BYTES
            )));
        }
        let path = format!("api/v1/file-transfer/{offer_id}/{index}");
        let target = self.url_target(&path, None);
        let port = self.https_port(true)?;
        let tls = self.tls()?;
        if expected_size == 0 {
            let request = Request {
                host: &self.host,
                port,
                target: &target,
                tls: Some(tls),
                timeouts: Timeouts {
                    connect: LONG_CONNECT_TIMEOUT,
                    read: Some(IMAGE_READ_TIMEOUT),
                },
                body_limit: 1024,
            };
            let resp = stoppable(stop, |cancel| {
                transport::get_while_moving(&request, &self.cancel, cancel)
            })?;
            if resp.status != 200 && resp.status != 206 {
                return Err(refused(resp.status, resp.reason));
            }
            if !resp.body.is_empty() {
                return Err(Error::Malformed("non-empty body for 0-byte file".into()).into());
            }
            return Ok(0);
        }

        let mut offset: u64 = 0;
        while offset < expected_size {
            let end = offset
                .saturating_add(CHUNK as u64 - 1)
                .min(expected_size - 1);
            let range = format!("bytes={offset}-{end}");
            let request = Request {
                host: &self.host,
                port,
                target: &target,
                tls: Some(tls.clone()),
                timeouts: Timeouts {
                    connect: LONG_CONNECT_TIMEOUT,
                    read: Some(IMAGE_READ_TIMEOUT),
                },
                body_limit: CHUNK + 1,
            };
            let mut received = 0;
            let response = stoppable(stop, |cancel| {
                transport::download_checked(
                    &request,
                    &self.cancel,
                    &[("Range", &range)],
                    cancel,
                    &mut |_, _| {},
                    |head, length| {
                        if length == 0 || length > end - offset + 1 {
                            return Err(Error::Malformed("unexpected range chunk length".into()));
                        }
                        match head.status {
                            206 if head.header("Content-Range").is_some_and(|value| {
                                validate_content_range(value, offset, length, expected_size)
                            }) =>
                            {
                                Ok(())
                            }
                            200 if offset == 0 && length == expected_size => Ok(()),
                            _ => Err(Error::Malformed("mismatched clipboard file range".into())),
                        }
                    },
                    |chunk| {
                        sink.write_all(chunk)?;
                        received += chunk.len() as u64;
                        Ok(())
                    },
                )
            })?;
            if !matches!(response.status, 200 | 206) {
                return Err(refused(response.status, response.reason));
            }
            offset += received;
        }
        Ok(offset)
    }

    /// Signals failure for a `KIND_FILE_CHUNK_REQ` ticket via `X-File-Transfer-Error` so the
    /// host aborts waiting immediately instead of timing out after 45 s.
    pub fn reject_file_transfer_chunk(
        &self,
        ticket: &str,
        reason: &str,
    ) -> Result<(), ImageClipboardError> {
        if !rubylight_protocol::clipboard_sync::is_hex_id(ticket, 16, 128) {
            return Err(Error::Malformed("invalid file chunk ticket".into()).into());
        }
        let clean: String = reason
            .chars()
            .filter(|c| c.is_ascii_graphic() || *c == ' ')
            .take(128)
            .collect();
        let header_val = if clean.is_empty() {
            "unavailable"
        } else {
            clean.as_str()
        };
        let path = format!("api/v1/file-transfer/chunk/{ticket}");
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: 4096,
        };
        let resp = transport::send_request(
            "POST",
            &request,
            &self.cancel,
            &[("X-File-Transfer-Error", header_val)],
            Some(transport::Body::empty()),
        )?;
        if resp.status != 200 {
            return Err(refused(resp.status, resp.reason));
        }
        Ok(())
    }

    /// Uploads a requested file chunk (`POST /api/v1/file-transfer/chunk/{ticket}`) in response
    /// to `KIND_FILE_CHUNK_REQ = 5`.
    pub fn upload_file_transfer_chunk(
        &self,
        ticket: &str,
        data: &[u8],
        stop: &TransferCancel,
    ) -> Result<(), ImageClipboardError> {
        if !rubylight_protocol::clipboard_sync::is_hex_id(ticket, 16, 128) {
            return Err(Error::Malformed("invalid file chunk ticket".into()).into());
        }
        let path = format!("api/v1/file-transfer/chunk/{ticket}");
        let target = self.url_target(&path, None);
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: 4096,
        };
        let upload = Upload {
            reader: &mut &data[..],
            length: data.len() as u64,
            content_type: "application/octet-stream",
            method: "POST",
        };
        let resp = stoppable(stop, |cancel| {
            transport::upload(&request, &self.cancel, upload, &mut |_, _| {}, cancel)
        })?;
        if resp.status != 200 {
            return Err(refused(resp.status, resp.reason));
        }
        Ok(())
    }

    /// Streams the PNG on the PC's clipboard directly into `sink`, or returns `Ok(None)` on 404.
    pub fn clipboard_image_stream(
        &self,
        sink: &mut dyn Write,
    ) -> Result<Option<u64>, ImageClipboardError> {
        let target = self.url_target("actions/clipboard", Some("type=png"));
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: MAX_CLIPBOARD_IMAGE_BYTES + 1,
        };
        let mut head_buf: Vec<u8> = Vec::with_capacity(24);
        let mut header_checked = false;
        let mut total: u64 = 0;
        let result = transport::probe_stream(
            &request,
            &self.cancel,
            None,
            &mut |status, headers, _| {
                if status == 404 {
                    return Err(Error::NotFound("/actions/clipboard".into()));
                }
                if status != 200 {
                    return Err(Error::Status {
                        code: i32::from(status),
                        message: String::new(),
                    });
                }
                let content_type = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("Content-Type"))
                    .map(|(_, v)| v.as_str());
                let is_png = content_type.is_some_and(|mime| {
                    mime.split(';')
                        .next()
                        .unwrap_or_default()
                        .trim()
                        .eq_ignore_ascii_case("image/png")
                });
                if !is_png {
                    return Err(Error::Malformed(format!(
                        "the PC sent {:?} for a clipboard image",
                        content_type.unwrap_or_default()
                    )));
                }
                if let Some(len) = headers
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case("Content-Length"))
                    .and_then(|(_, v)| v.parse::<u64>().ok())
                    && len > MAX_CLIPBOARD_IMAGE_BYTES as u64
                {
                    return Err(Error::InvalidArgument(format!(
                        "too_large:The PC's image has {len} bytes, over {MAX_CLIPBOARD_IMAGE_BYTES}"
                    )));
                }
                Ok(())
            },
            &mut |chunk| {
                total += chunk.len() as u64;
                if total > MAX_CLIPBOARD_IMAGE_BYTES as u64 {
                    return Err(Error::InvalidArgument(format!(
                        "too_large:The image has over {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
                    )));
                }
                if !header_checked {
                    let take = (24 - head_buf.len()).min(chunk.len());
                    head_buf.extend_from_slice(&chunk[..take]);
                    if head_buf.len() == 24 {
                        if let Err(err) = png_size(&head_buf) {
                            let tag = match &err {
                                ImageClipboardError::TooLarge(_) => "too_large",
                                _ => "not_png",
                            };
                            return Err(Error::InvalidArgument(format!("{tag}:{err}")));
                        }
                        header_checked = true;
                        sink.write_all(&head_buf)?;
                        if take < chunk.len() {
                            sink.write_all(&chunk[take..])?;
                        }
                    }
                } else {
                    sink.write_all(chunk)?;
                }
                Ok(())
            },
        );
        match result {
            Ok(_) => {
                if !header_checked {
                    png_size(&head_buf)?;
                }
                sink.flush()
                    .map_err(|e| ImageClipboardError::Host(Error::Io(e)))?;
                Ok(Some(total))
            }
            Err(Error::NotFound(_)) => Ok(None),
            Err(Error::Status { code, message }) => Err(refused(code as u16, message)),
            Err(Error::InvalidArgument(msg)) if msg.starts_with("too_large:") => Err(
                ImageClipboardError::TooLarge(msg["too_large:".len()..].to_owned()),
            ),
            Err(Error::InvalidArgument(msg)) if msg.starts_with("not_png:") => Err(
                ImageClipboardError::NotPng(msg["not_png:".len()..].to_owned()),
            ),
            Err(e) => Err(ImageClipboardError::Host(e)),
        }
    }

    /// Reads and checks a PNG file's header against limits, then uploads it to the PC clipboard.
    pub fn send_clipboard_image_file(&self, path: &Path) -> Result<(), ImageClipboardError> {
        let mut file =
            std::fs::File::open(path).map_err(|e| ImageClipboardError::Host(Error::Io(e)))?;
        let length = file
            .metadata()
            .map_err(|e| ImageClipboardError::Host(Error::Io(e)))?
            .len();
        if length > MAX_CLIPBOARD_IMAGE_BYTES as u64 {
            return Err(ImageClipboardError::TooLarge(format!(
                "{length} bytes, over {MAX_CLIPBOARD_IMAGE_BYTES}"
            )));
        }
        let mut head = [0u8; 24];
        let mut got = 0;
        while got < head.len() {
            match file.read(&mut head[got..]) {
                Ok(0) => break,
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ImageClipboardError::Host(Error::Io(e))),
            }
        }
        png_size(&head[..got])?;
        use std::io::Seek;
        file.seek(std::io::SeekFrom::Start(0))
            .map_err(|e| ImageClipboardError::Host(Error::Io(e)))?;
        let target = self.url_target("actions/clipboard", Some("type=png"));
        let request = Request {
            host: &self.host,
            port: self.https_port(true)?,
            target: &target,
            tls: Some(self.tls()?),
            timeouts: Timeouts {
                connect: LONG_CONNECT_TIMEOUT,
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: MAX_CLIPBOARD_IMAGE_BYTES + 1,
        };
        let upload = Upload {
            reader: &mut file,
            length,
            content_type: "image/png",
            method: "POST",
        };
        let response = transport::upload(
            &request,
            &self.cancel,
            upload,
            &mut |_, _| {},
            &Default::default(),
        )?;
        write_answer(response)
    }
}

fn validate_content_range(header: &str, start: u64, len: u64, expected_size: u64) -> bool {
    if len == 0 {
        return false;
    }
    let Some(spec) = header.trim().strip_prefix("bytes ") else {
        return false;
    };
    let Some((range_part, total_part)) = spec.split_once('/') else {
        return false;
    };
    let Some((s_str, e_str)) = range_part.split_once('-') else {
        return false;
    };
    let (Ok(s), Ok(e)) = (s_str.parse::<u64>(), e_str.parse::<u64>()) else {
        return false;
    };
    let Some(expected_end) = start.checked_add(len - 1) else {
        return false;
    };
    if s != start || e != expected_end {
        return false;
    }
    total_part == "*" || total_part.parse::<u64>().ok() == Some(expected_size)
}

#[cfg(test)]
mod content_range_tests {
    use super::*;

    /// A PNG's signature and IHDR chunk; the rest isn't read here.
    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(b"\0\0\0\x0dIHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]);
        png
    }

    fn response(status: u16, content_type: Option<&str>, body: Vec<u8>) -> transport::Response {
        transport::Response {
            status,
            reason: "Reason".into(),
            content_type: content_type.map(str::to_owned),
            headers: Vec::new(),
            body,
        }
    }

    #[test]
    fn content_range_validation_rejects_mismatched_and_overflowing_headers() {
        assert!(validate_content_range("bytes 0-3/8", 0, 4, 8));
        assert!(validate_content_range("bytes 4-7/*", 4, 4, 8));
        assert!(!validate_content_range("bytes 0-3/8", 4, 4, 8));
        assert!(!validate_content_range("bytes 4-6/8", 4, 4, 8));
        assert!(!validate_content_range("bytes 4-7/9", 4, 4, 8));
        assert!(!validate_content_range("items 0-3/8", 0, 4, 8));
        assert!(!validate_content_range("bytes 0-3/8", u64::MAX, 4, 8));
    }

    #[test]
    fn a_newer_copy_ends_an_upload_and_a_download_the_host_holds_back() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        // Accepts both and never reads or answers.
        let held = std::thread::spawn(move || [0; 2].map(|_| listener.accept().unwrap()));
        let host = transport::Host::parse("127.0.0.1").unwrap();
        let request = Request {
            host: &host,
            port,
            target: "clipboard",
            tls: None,
            timeouts: Timeouts {
                connect: Duration::from_secs(5),
                read: Some(IMAGE_READ_TIMEOUT),
            },
            body_limit: 64,
        };
        let data = vec![7; 32 << 20];
        for upload in [true, false] {
            let stop = TransferCancel::new();
            std::thread::scope(|scope| {
                let transfer = scope.spawn(|| {
                    stoppable(&stop, |cancel| {
                        if !upload {
                            return transport::get_while_moving(
                                &request,
                                &Default::default(),
                                cancel,
                            );
                        }
                        let body = Upload {
                            reader: &mut &data[..],
                            length: data.len() as u64,
                            content_type: "image/png",
                            method: "POST",
                        };
                        let progress = &mut |_, _| {};
                        transport::upload(&request, &Default::default(), body, progress, cancel)
                    })
                });
                // Past the wait for `100 Continue`, so the upload is in its body.
                std::thread::sleep(Duration::from_millis(if upload { 1300 } else { 100 }));
                assert!(!transfer.is_finished());
                let newer = std::time::Instant::now();
                stop.cancel();
                assert!(matches!(transfer.join().unwrap(), Err(Error::Cancelled)));
                assert!(newer.elapsed() < Duration::from_secs(1));
            });
            // One that waited its turn behind it never starts.
            let late = stoppable(&stop, |_| -> Result<(), Error> { panic!("it started") });
            assert!(matches!(late, Err(Error::Cancelled)));
        }
        held.join().unwrap();
    }

    #[test]
    fn a_png_header_is_checked_against_the_hosts_limits() {
        assert_eq!(png_size(&png_header(2, 1)).unwrap(), (2, 1));
        assert_eq!(png_size(&png_header(16384, 2048)).unwrap(), (16384, 2048));
        for (width, height) in [(16385, 1), (1, 16385), (8193, 4096)] {
            assert!(
                matches!(
                    png_size(&png_header(width, height)),
                    Err(ImageClipboardError::TooLarge(_))
                ),
                "{width}x{height}"
            );
        }
        let mut large = png_header(1, 1);
        large.resize(MAX_CLIPBOARD_IMAGE_BYTES + 1, 0);
        assert!(matches!(
            png_size(&large),
            Err(ImageClipboardError::TooLarge(_))
        ));
        let mut wrong_chunk = png_header(1, 1);
        wrong_chunk[12..16].copy_from_slice(b"IDAT");
        for broken in [
            b"GIF89a".to_vec(),
            Vec::new(),
            PNG_SIGNATURE.to_vec(),
            png_header(1, 1)[..20].to_vec(),
            wrong_chunk,
            png_header(0, 1),
            png_header(1, 0),
        ] {
            assert!(
                matches!(png_size(&broken), Err(ImageClipboardError::NotPng(_))),
                "{broken:?}"
            );
        }
    }

    #[test]
    fn every_status_the_route_documents_has_its_error() {
        let png = png_header(3, 3);
        assert_eq!(
            read_answer(response(200, Some("image/png"), png.clone())).unwrap(),
            Some(png.clone())
        );
        assert_eq!(
            read_answer(response(200, Some("Image/PNG; x=1"), png.clone())).unwrap(),
            Some(png.clone())
        );
        assert!(
            read_answer(response(404, None, Vec::new()))
                .unwrap()
                .is_none()
        );
        // An answer of the wrong type, or no PNG, never reaches the device's clipboard.
        for (content_type, body) in [
            (Some("text/plain"), png.clone()),
            (None, png.clone()),
            (Some("image/png"), b"<root status_code=\"404\"/>".to_vec()),
            (Some("image/png"), png_header(20000, 1)),
        ] {
            assert!(
                read_answer(response(200, content_type, body)).is_err(),
                "{content_type:?}"
            );
        }
        for (status, check) in [
            (
                400,
                (|e| matches!(e, ImageClipboardError::NotPng(_)))
                    as fn(&ImageClipboardError) -> bool,
            ),
            (403, |e| matches!(e, ImageClipboardError::Forbidden)),
            (413, |e| matches!(e, ImageClipboardError::TooLarge(_))),
            (415, |e| matches!(e, ImageClipboardError::Unsupported)),
            (500, |e| {
                matches!(
                    e,
                    ImageClipboardError::Host(Error::Status { code: 500, .. })
                )
            }),
        ] {
            let read = read_answer(response(status, None, Vec::new())).unwrap_err();
            let write = write_answer(response(status, None, Vec::new())).unwrap_err();
            assert!(
                check(&read) && check(&write),
                "{status}: {read:?} {write:?}"
            );
        }
        assert!(write_answer(response(200, None, Vec::new())).is_ok());
        // A 404 on a write is the route missing, not an empty clipboard.
        assert!(matches!(
            write_answer(response(404, None, Vec::new())),
            Err(ImageClipboardError::Host(Error::Status { code: 404, .. }))
        ));
        assert!(matches!(
            write_answer(response(200, Some("application/xml"), b"<root/>".to_vec())),
            Err(ImageClipboardError::Host(Error::Malformed(_)))
        ));
    }

    #[test]
    fn download_clipboard_blob_id_validation_matches_blob_ref_is_valid() {
        for valid in [
            "a",
            "0123456789abcdef",
            "blob_123-XYZ",
            "sunshine-blob_ID-42",
        ] {
            let blob = rubylight_protocol::clipboard_sync::BlobRef {
                id: valid.into(),
                mime: rubylight_protocol::clipboard_sync::MIME_PNG.into(),
                size: 128,
            };
            assert!(blob.is_valid(), "{valid}");
            assert!(validate_clipboard_blob_id(valid).is_ok(), "{valid}");
        }
        let too_long = "a".repeat(129);
        for invalid in [
            "",
            "../etc/passwd",
            "a/b",
            "a\\b",
            "bad id",
            "id?q=1",
            too_long.as_str(),
        ] {
            let blob = rubylight_protocol::clipboard_sync::BlobRef {
                id: invalid.into(),
                mime: rubylight_protocol::clipboard_sync::MIME_PNG.into(),
                size: 128,
            };
            assert!(!blob.is_valid(), "{invalid}");
            assert!(
                matches!(
                    validate_clipboard_blob_id(invalid),
                    Err(ImageClipboardError::Host(Error::Malformed(_)))
                ),
                "{invalid}"
            );
        }
    }
}
