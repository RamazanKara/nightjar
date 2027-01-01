//! Golden audio, Reed-Solomon FEC, and video receive integration tests against
//! the recorded digests in `golden/golden.txt`, linked as one test binary.

#[path = "golden/mod.rs"]
mod golden;

#[path = "golden_media/audio.rs"]
mod audio;
#[path = "golden_media/fec.rs"]
mod fec;
#[path = "golden_media/video.rs"]
mod video;
