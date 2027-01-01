//! Shared format selection against actual DESCRIBE replies.
use crate::color::*;
use crate::stream_settings::*;

const HEVC: u32 = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265;
const AV1: u32 = VIDEO_FORMAT_H264 | VIDEO_FORMAT_AV1_MAIN8;
const ALL_SCM: u32 = SCM_H264 | SCM_HEVC | SCM_AV1_MAIN8 | SCM_HEVC_MAIN10 | SCM_AV1_MAIN10
    | SCM_H264_HIGH8_444 | SCM_HEVC_REXT8_444 | SCM_AV1_HIGH8_444;
const DECODES_ALL: u32 = YUV444_FORMATS | SDR10_FORMATS;

fn wants(yuv444: bool, sdr10: bool) -> Wants {
    Wants { yuv444, sdr10, ..Default::default() }
}

/// A PC that streams HEVC and AV1.
fn describe() -> crate::rtsp::DescribeInfo {
    crate::rtsp::DescribeInfo::parse("sprop-parameter-sets=AAAAAU\r\na=rtpmap:98 AV1/90000\r\n")
}

#[test]
fn nothing_is_added_with_both_settings_off() {
    let offer = crate::color::offer(HEVC, Wants::default(), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer, Offer { formats: HEVC, yuv444: Err(Refusal::Off), sdr10: Err(Refusal::Off) });
    assert!(notices(&offer, VIDEO_FORMAT_H265).is_empty());
}

#[test]
fn yuv444_offers_the_streamed_familys_444_format_and_the_pc_picks_it() {
    let offer = crate::color::offer(HEVC, wants(true, false), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_REXT8_444);
    assert_eq!(offer.yuv444, Ok(()));
    let picked = describe().select_video_format(offer.formats, ALL_SCM);
    assert_eq!(picked, VIDEO_FORMAT_H265_REXT8_444);
    assert!(notices(&offer, picked).is_empty());
    let offer = crate::color::offer(VIDEO_FORMAT_H264, wants(true, false), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, VIDEO_FORMAT_H264 | VIDEO_FORMAT_H264_HIGH8_444);
    let offer = crate::color::offer(AV1, wants(true, false), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, AV1 | VIDEO_FORMAT_AV1_HIGH8_444);
}

#[test]
fn sdr10_offers_main10_and_the_pc_picks_it_without_hdr() {
    let offer = crate::color::offer(HEVC, wants(false, true), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
    let picked = describe().select_video_format(offer.formats, ALL_SCM);
    assert_eq!(picked, VIDEO_FORMAT_H265_MAIN10);
    assert!(notices(&offer, picked).is_empty());
    let offer = crate::color::offer(AV1, wants(false, true), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, AV1 | VIDEO_FORMAT_AV1_MAIN10);
    let offer = crate::color::offer(VIDEO_FORMAT_H264, wants(false, true), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.sdr10, Err(Refusal::Decoder(String::new())), "H.264 has no Main10");
}

#[test]
fn yuv444_wins_over_sdr10_when_the_pc_takes_it_and_says_so() {
    let offer = crate::color::offer(HEVC, wants(true, true), DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_REXT8_444, "Main10 would outrank RExt 4:4:4");
    assert_eq!(offer.sdr10, Err(Refusal::Yuv444));
    let picked = describe().select_video_format(offer.formats, ALL_SCM);
    assert_eq!(picked, VIDEO_FORMAT_H265_REXT8_444);
    assert_eq!(notices(&offer, picked), [Notice::Sdr10Unavailable(Refusal::Yuv444)]);
    // A PC without HEVC 4:4:4 keeps 10-bit SDR.
    let offer = crate::color::offer(HEVC, wants(true, true), DECODES_ALL, "", ALL_SCM & !SCM_HEVC_REXT8_444);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
    assert_eq!((offer.yuv444.clone(), offer.sdr10.clone()), (Err(Refusal::Host), Ok(())));
    assert_eq!(notices(&offer, VIDEO_FORMAT_H265_MAIN10), [Notice::Yuv444Unavailable(Refusal::Host)]);
}

/// The PC encodes HEVC RExt 4:4:4 10-bit (NVENC): both settings on ask for it, and the
/// handshake picks it over Main10 and 8-bit 4:4:4, so the stream is both.
#[test]
fn both_settings_ask_for_10_bit_4_4_4_where_the_device_and_the_pc_have_it() {
    assert_eq!(YUV444_10_FORMATS, VIDEO_FORMAT_H265_REXT10_444);
    assert_eq!(YUV444_10_FORMATS & (YUV444_FORMATS | SDR10_FORMATS), 0);
    assert_eq!(YUV444_10_FORMATS & VIDEO_FORMAT_MASK_10BIT & VIDEO_FORMAT_MASK_YUV444, YUV444_10_FORMATS);
    let scm = ALL_SCM | SCM_HEVC_REXT10_444;
    let decodes = DECODES_ALL | YUV444_10_FORMATS;
    let offer = crate::color::offer(HEVC, wants(true, true), decodes, "", scm);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_REXT10_444);
    assert_eq!((offer.yuv444.clone(), offer.sdr10.clone()), (Ok(()), Ok(())));
    let picked = describe().select_video_format(offer.formats, scm);
    assert_eq!(picked, VIDEO_FORMAT_H265_REXT10_444);
    assert!(notices(&offer, picked).is_empty());
    // One setting alone never asks for it.
    assert_eq!(crate::color::offer(HEVC, wants(true, false), decodes, "", scm).formats, HEVC | VIDEO_FORMAT_H265_REXT8_444);
    assert_eq!(crate::color::offer(HEVC, wants(false, true), decodes, "", scm).formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
    // A device without it, or a PC without it, keeps 4:4:4 and says why 10-bit isn't used.
    for (decodes, scm) in [(DECODES_ALL, scm), (decodes, ALL_SCM)] {
        let offer = crate::color::offer(HEVC, wants(true, true), decodes, "", scm);
        assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_REXT8_444);
        assert_eq!(offer.sdr10, Err(Refusal::Yuv444));
    }
    // H.264 has no 10-bit 4:4:4, an AV1 stream can't pick HEVC's, and HDR takes the stream.
    assert_eq!(crate::color::offer(VIDEO_FORMAT_H264, wants(true, true), decodes, "", scm).formats, VIDEO_FORMAT_H264 | VIDEO_FORMAT_H264_HIGH8_444);
    assert_eq!(crate::color::offer(AV1, wants(true, true), decodes, "", scm).formats, AV1 | VIDEO_FORMAT_AV1_HIGH8_444);
    let hdr = crate::color::offer(HEVC | VIDEO_FORMAT_H265_MAIN10, Wants { hdr: true, ..wants(true, true) }, decodes, "", scm);
    assert_eq!(hdr.formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
}

#[test]
fn the_decoder_gate_offers_only_what_decodes_and_names_why() {
    let offer = crate::color::offer(HEVC, wants(true, true), VIDEO_FORMAT_H265_MAIN10, "no HEVC 4:4:4 on the GPU decoder", ALL_SCM);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
    let reason = Refusal::Decoder("no HEVC 4:4:4 on the GPU decoder".into());
    assert_eq!(offer.yuv444, Err(reason.clone()));
    assert_eq!(notices(&offer, VIDEO_FORMAT_H265_MAIN10), [Notice::Yuv444Unavailable(reason)]);
    let offer = crate::color::offer(HEVC, wants(false, true), 0, "no Main10 decoder", ALL_SCM);
    assert_eq!(offer.formats, HEVC);
    assert_eq!(notices(&offer, VIDEO_FORMAT_H265), [Notice::Sdr10Unavailable(Refusal::Decoder("no Main10 decoder".into()))]);
}

#[test]
fn hdr_packed_and_pyrowave_take_the_stream_first() {
    let hdr = Wants { hdr: true, ..wants(true, true) };
    let offer = crate::color::offer(HEVC | VIDEO_FORMAT_H265_MAIN10, hdr, DECODES_ALL, "", ALL_SCM);
    assert_eq!(offer.formats, HEVC | VIDEO_FORMAT_H265_MAIN10);
    assert_eq!((offer.yuv444.clone(), offer.sdr10.clone()), (Err(Refusal::Hdr), Err(Refusal::Hdr)));
    assert!(notices(&offer, VIDEO_FORMAT_H265_MAIN10).is_empty(), "HDR is what was asked for");
    let packed = crate::color::offer(HEVC, Wants { packed444: true, ..wants(true, true) }, DECODES_ALL, "", ALL_SCM);
    assert_eq!((packed.formats, packed.yuv444, packed.sdr10), (HEVC, Err(Refusal::Packed444), Err(Refusal::Packed444)));
    let pyrowave = crate::color::offer(HEVC, Wants { pyrowave: true, ..wants(true, true) }, DECODES_ALL, "", ALL_SCM);
    assert_eq!((pyrowave.formats, pyrowave.yuv444, pyrowave.sdr10), (HEVC, Err(Refusal::PyroWave), Err(Refusal::PyroWave)));
}

#[test]
fn a_pc_that_encodes_none_of_them_is_named_and_an_8_bit_answer_is_told() {
    let offer = crate::color::offer(HEVC, wants(true, true), DECODES_ALL, "", SCM_H264 | SCM_HEVC);
    assert_eq!(offer.formats, HEVC);
    assert_eq!(notices(&offer, VIDEO_FORMAT_H265), [Notice::Yuv444Unavailable(Refusal::Host), Notice::Sdr10Unavailable(Refusal::Host)]);
    // A PC that reports no codec support streams neither.
    assert_eq!(crate::color::offer(HEVC, wants(true, true), DECODES_ALL, "", 0).formats, HEVC);
    // Offered, but the stream came back 8-bit.
    let offer = crate::color::offer(HEVC, wants(false, true), DECODES_ALL, "", ALL_SCM);
    assert_eq!(notices(&offer, VIDEO_FORMAT_H265), [Notice::Sdr10NotAccepted]);
    // The streamed family's formats only: HEVC 4:4:4 does not help an AV1 stream.
    let both = VIDEO_FORMAT_H264 | VIDEO_FORMAT_H265 | VIDEO_FORMAT_AV1_MAIN8;
    let offer = crate::color::offer(both, wants(true, false), VIDEO_FORMAT_H265_REXT8_444, "", ALL_SCM);
    assert_eq!((offer.formats, offer.yuv444), (both, Err(Refusal::Host)));
}

/// Android's rule: AV1 makes way for HEVC when only HEVC carries the 4:4:4 or 10-bit format
/// asked for, so the handshake doesn't take AV1 8-bit 4:2:0 first.
#[test]
fn av1_makes_way_when_only_hevc_carries_the_format_asked_for() {
    let both = AV1 | VIDEO_FORMAT_H265;
    let hevc_only = DECODES_ALL & !(VIDEO_FORMAT_AV1_MAIN10 | VIDEO_FORMAT_AV1_HIGH8_444);
    assert_eq!(av1_given_up(both, wants(false, true), hevc_only, ALL_SCM), VIDEO_FORMAT_AV1_MAIN10, "AV1 Main10 doesn't decode");
    assert_eq!(av1_given_up(both, wants(false, true), DECODES_ALL, ALL_SCM & !SCM_AV1_MAIN10), VIDEO_FORMAT_AV1_MAIN10, "the PC lacks it");
    assert_eq!(av1_given_up(both, wants(true, false), hevc_only, ALL_SCM), VIDEO_FORMAT_AV1_HIGH8_444);
    // 4:4:4 first: AV1 4:4:4 keeps AV1; neither 4:4:4 lets 10-bit decide.
    assert_eq!(av1_given_up(both, wants(true, true), DECODES_ALL & !VIDEO_FORMAT_AV1_MAIN10, ALL_SCM), 0);
    assert_eq!(av1_given_up(both, wants(true, true), SDR10_FORMATS & !VIDEO_FORMAT_AV1_MAIN10, ALL_SCM), VIDEO_FORMAT_AV1_MAIN10);
    // Nothing to give up for: AV1 carries it, HEVC doesn't either, nothing asked, no HEVC, HDR.
    assert_eq!(av1_given_up(both, wants(false, true), DECODES_ALL, ALL_SCM), 0);
    assert_eq!(av1_given_up(both, wants(false, true), 0, ALL_SCM), 0);
    assert_eq!(av1_given_up(both, wants(false, false), hevc_only, ALL_SCM), 0);
    assert_eq!(av1_given_up(AV1, wants(false, true), hevc_only, ALL_SCM), 0);
    assert_eq!(av1_given_up(both, Wants { hdr: true, ..wants(false, true) }, hevc_only, ALL_SCM), 0);
    // With AV1 left out the offer adds HEVC Main10, which the handshake then picks.
    let offer = crate::color::offer(both & !VIDEO_FORMAT_AV1_MAIN8, wants(false, true), hevc_only, "", ALL_SCM);
    assert_eq!((offer.formats, offer.sdr10), (HEVC | VIDEO_FORMAT_H265_MAIN10, Ok(())));
}
