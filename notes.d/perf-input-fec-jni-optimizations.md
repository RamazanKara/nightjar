## en
- **Lower input, Android video, and FEC overhead.** Direct-UDP input sealing now uses hardware-accelerated AES-128-GCM with single-copy framing, Android video submission inspects frames in a single pass with coalesced fallback array copies, and depacketizing, reordered lookahead tracking, and ARM64/non-GFNI FEC recovery avoid redundant scans.
