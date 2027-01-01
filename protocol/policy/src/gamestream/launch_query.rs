//! Parts of the `/launch` and `/resume` query.

use crate::http::{DisplayLuminance, HostCapabilities};

impl DisplayLuminance {
    /// The launch parameters, in Android's order. `{:?}` keeps a decimal point, as Java's
    /// `Float.toString` does, with a locale-independent separator.
    pub fn query_parameters(&self) -> String {
        format!(
            "&minBrightness={:?}&maxBrightness={:?}&maxAverageBrightness={:?}",
            self.min_nits, self.max_nits, self.max_full_frame_nits
        )
    }
}

impl HostCapabilities {
    /// NVIDIA's picture enhancements as launch parameters, only those the host offers.
    pub fn enhancement_parameters(&self, rtx_hdr: Option<bool>, rtx_video: Option<bool>) -> String {
        let mut out = String::new();
        for (k, v) in rubylight_protocol::nvidia_enhance::launch_parameters(
            self.nvidia_enhancements(),
            rtx_hdr,
            rtx_video,
        ) {
            out.push('&');
            out.push_str(k);
            out.push('=');
            out.push_str(v);
        }
        out
    }
}
