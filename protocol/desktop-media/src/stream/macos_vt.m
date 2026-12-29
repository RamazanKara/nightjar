// Direct VideoToolbox hardware decompression bridge for macOS and iOS (H.264, HEVC, AV1).
// Compiled with `-fobjc-arc -Wall -Werror`.

#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <VideoToolbox/VideoToolbox.h>
#include <math.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

typedef void (*NJVTOutputCallback)(
    void *ctx,
    void *pixel_buffer,
    uint64_t pts_us,
    int32_t status,
    uint32_t info_flags
);

@interface NJVTSession : NSObject {
@public
    VTDecompressionSessionRef session;
    CMVideoFormatDescriptionRef formatDesc;
    NJVTOutputCallback callback;
    void *callbackCtx;
    // NJVT_ACCELERATION_*, read once after the session is created.
    int32_t acceleration;
}
@end

@implementation NJVTSession
- (void)dealloc {
    if (session) {
        VTDecompressionSessionWaitForAsynchronousFrames(session);
        VTDecompressionSessionInvalidate(session);
        CFRelease(session);
        session = NULL;
    }
    if (formatDesc) {
        CFRelease(formatDesc);
        formatDesc = NULL;
    }
}
@end

static void nj_vt_output_trampoline(
    void *decompressionOutputRefCon,
    void *sourceFrameRefCon,
    OSStatus status,
    VTDecodeInfoFlags infoFlags,
    CVImageBufferRef imageBuffer,
    CMTime presentationTimeStamp,
    CMTime presentationDuration
) {
    (void)sourceFrameRefCon;
    (void)presentationDuration;
    NJVTSession *s = (__bridge NJVTSession *)decompressionOutputRefCon;
    if (!s || !s->callback) {
        return;
    }
    uint64_t pts_us = 0;
    if (CMTIME_IS_NUMERIC(presentationTimeStamp) && presentationTimeStamp.value >= 0) {
        if (presentationTimeStamp.timescale == 1000000) {
            pts_us = (uint64_t)presentationTimeStamp.value;
        } else {
            CMTime scaled = CMTimeConvertScale(presentationTimeStamp, 1000000, kCMTimeRoundingMethod_Default);
            if (scaled.value > 0) {
                pts_us = (uint64_t)scaled.value;
            }
        }
    }
    if (status == noErr && imageBuffer != NULL) {
        CFRetain(imageBuffer);
        s->callback(s->callbackCtx, (void *)imageBuffer, pts_us, 0, (uint32_t)infoFlags);
    } else {
        s->callback(s->callbackCtx, NULL, pts_us, (int32_t)status, (uint32_t)infoFlags);
    }
}

// Mirrors `VtAcceleration::from_code` in `macos_vt.rs`.
enum {
    NJVT_ACCELERATION_UNKNOWN = 0,
    NJVT_ACCELERATION_HARDWARE = 1,
    NJVT_ACCELERATION_SOFTWARE = 2,
};

/// Whether VideoToolbox says `session` decodes in hardware. Unknown when the property cannot be
/// read (iOS and tvOS before 17) or is not a boolean.
static int32_t nj_vt_query_acceleration(VTDecompressionSessionRef session) {
    int32_t acceleration = NJVT_ACCELERATION_UNKNOWN;
    if (@available(iOS 17.0, tvOS 17.0, *)) {
        CFTypeRef value = NULL;
        OSStatus status = VTSessionCopyProperty(
            session,
            kVTDecompressionPropertyKey_UsingHardwareAcceleratedVideoDecoder,
            kCFAllocatorDefault,
            &value
        );
        if (status == noErr && value && CFGetTypeID(value) == CFBooleanGetTypeID()) {
            acceleration = CFBooleanGetValue((CFBooleanRef)value)
                ? NJVT_ACCELERATION_HARDWARE
                : NJVT_ACCELERATION_SOFTWARE;
        } else {
            NSLog(@"VideoToolbox decoder acceleration unavailable (OSStatus %d, value type %@)",
                (int)status, value ? @"unexpected" : @"missing");
        }
        if (value) CFRelease(value);
    }
    return acceleration;
}

static void *nj_vt_finish_session(
    CMVideoFormatDescriptionRef formatDesc,
    uint32_t pixel_format,
    bool require_hw,
    NJVTOutputCallback cb,
    void *cb_ctx
) {
    if (!formatDesc || !cb) {
        if (formatDesc) CFRelease(formatDesc);
        return NULL;
    }
    NJVTSession *s = [NJVTSession new];
    s->formatDesc = formatDesc;
    s->callback = cb;
    s->callbackCtx = cb_ctx;

#if TARGET_OS_OSX
    NSMutableDictionary *decoderSpec = [NSMutableDictionary dictionaryWithObject:@YES
        forKey:(__bridge NSString *)kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder];
    if (require_hw) {
        decoderSpec[(__bridge NSString *)kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder] = @YES;
    }
    CFDictionaryRef decoderSpecRef = (__bridge CFDictionaryRef)decoderSpec;
#else
    (void)require_hw;
    // Keep automatic selection on iOS and tvOS, including when diagnostics are available.
    CFDictionaryRef decoderSpecRef = NULL;
#endif

    NSDictionary *destAttrs = @{
        (__bridge NSString *)kCVPixelBufferPixelFormatTypeKey: @(pixel_format),
        (__bridge NSString *)kCVPixelBufferIOSurfacePropertiesKey: @{},
        (__bridge NSString *)kCVPixelBufferMetalCompatibilityKey: @YES,
    };

    VTDecompressionOutputCallbackRecord record;
    record.decompressionOutputCallback = nj_vt_output_trampoline;
    record.decompressionOutputRefCon = (__bridge void *)s;

    OSStatus status = VTDecompressionSessionCreate(
        kCFAllocatorDefault,
        formatDesc,
        decoderSpecRef,
        (__bridge CFDictionaryRef)destAttrs,
        &record,
        &s->session
    );
    if (status != noErr || s->session == NULL) {
        NSLog(@"VTDecompressionSessionCreate failed: OSStatus %d (hardware required: %d)",
            (int)status, (int)(require_hw && decoderSpecRef != NULL));
        // Release the ARC-owned session object instead of leaking it (and its
        // formatDesc) for the process lifetime: nil-ing the strong local releases
        // the [NJVTSession new] reference now, and its dealloc releases formatDesc
        // and any partially created VT session. (The __bridge_retained transfer to
        // Rust only happens on the success path below; ARC would also release a
        // strong local left untouched at return, but releasing explicitly here
        // keeps the failure path's ownership obvious and immediate.)
        s = nil;
        return NULL;
    }

    VTSessionSetProperty(s->session, kVTDecompressionPropertyKey_RealTime, kCFBooleanTrue);
    // Keep at least 4 IOSurfaces warm in VideoToolbox's output pool (displayed + held +
    // frame-gen/present + decoding) to avoid per-frame IOSurface allocation and texture-cache
    // churn without adding decode queue depth.
    VTSessionSetProperty(
        s->session,
        kVTDecompressionPropertyKey_OutputPoolRequestedMinimumBufferCount,
        (__bridge CFNumberRef)@4
    );
#if TARGET_OS_OSX
    // Keep hardware decode at lowest latency on battery instead of power-efficiency throttling.
    VTSessionSetProperty(
        s->session,
        kVTDecompressionPropertyKey_MaximizePowerEfficiency,
        kCFBooleanFalse
    );
#endif
    s->acceleration = nj_vt_query_acceleration(s->session);
    return (__bridge_retained void *)s;
}

void *nj_vt_create_h264(
    const uint8_t *const *sps,
    const size_t *sps_sizes,
    size_t sps_count,
    const uint8_t *const *pps,
    const size_t *pps_sizes,
    size_t pps_count,
    uint32_t pixel_format,
    bool require_hw,
    NJVTOutputCallback cb,
    void *cb_ctx
) {
    @autoreleasepool {
        if (sps_count == 0 || pps_count == 0 || !sps || !sps_sizes || !pps || !pps_sizes) {
            return NULL;
        }
        size_t total = sps_count + pps_count;
        const uint8_t **ptrs = (const uint8_t **)calloc(total, sizeof(const uint8_t *));
        size_t *sizes = (size_t *)calloc(total, sizeof(size_t));
        if (!ptrs || !sizes) {
            free(ptrs);
            free(sizes);
            return NULL;
        }
        for (size_t i = 0; i < sps_count; i++) {
            ptrs[i] = sps[i];
            sizes[i] = sps_sizes[i];
        }
        for (size_t i = 0; i < pps_count; i++) {
            ptrs[sps_count + i] = pps[i];
            sizes[sps_count + i] = pps_sizes[i];
        }
        CMVideoFormatDescriptionRef formatDesc = NULL;
        OSStatus status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
            kCFAllocatorDefault,
            total,
            ptrs,
            sizes,
            4,
            &formatDesc
        );
        free(ptrs);
        free(sizes);
        if (status != noErr || !formatDesc) {
            if (formatDesc) CFRelease(formatDesc);
            return NULL;
        }
        return nj_vt_finish_session(formatDesc, pixel_format, require_hw, cb, cb_ctx);
    }
}

void *nj_vt_create_hevc(
    const uint8_t *const *vps,
    const size_t *vps_sizes,
    size_t vps_count,
    const uint8_t *const *sps,
    const size_t *sps_sizes,
    size_t sps_count,
    const uint8_t *const *pps,
    const size_t *pps_sizes,
    size_t pps_count,
    uint32_t pixel_format,
    bool require_hw,
    NJVTOutputCallback cb,
    void *cb_ctx
) {
    @autoreleasepool {
        if (vps_count == 0 || sps_count == 0 || pps_count == 0 || !vps || !vps_sizes || !sps || !sps_sizes || !pps || !pps_sizes) {
            return NULL;
        }
        size_t total = vps_count + sps_count + pps_count;
        const uint8_t **ptrs = (const uint8_t **)calloc(total, sizeof(const uint8_t *));
        size_t *sizes = (size_t *)calloc(total, sizeof(size_t));
        if (!ptrs || !sizes) {
            free(ptrs);
            free(sizes);
            return NULL;
        }
        size_t idx = 0;
        for (size_t i = 0; i < vps_count; i++, idx++) {
            ptrs[idx] = vps[i];
            sizes[idx] = vps_sizes[i];
        }
        for (size_t i = 0; i < sps_count; i++, idx++) {
            ptrs[idx] = sps[i];
            sizes[idx] = sps_sizes[i];
        }
        for (size_t i = 0; i < pps_count; i++, idx++) {
            ptrs[idx] = pps[i];
            sizes[idx] = pps_sizes[i];
        }
        CMVideoFormatDescriptionRef formatDesc = NULL;
        OSStatus status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
            kCFAllocatorDefault,
            total,
            ptrs,
            sizes,
            4,
            NULL,
            &formatDesc
        );
        free(ptrs);
        free(sizes);
        if (status != noErr || !formatDesc) {
            if (formatDesc) CFRelease(formatDesc);
            return NULL;
        }
        return nj_vt_finish_session(formatDesc, pixel_format, require_hw, cb, cb_ctx);
    }
}

/// The format description's colour extensions for an AV1 header's CICP primaries, transfer and
/// matrix. A code without a CoreMedia name is left out.
static void nj_vt_add_cicp_color(NSMutableDictionary *extensions, const uint8_t *color) {
    CFStringRef primaries = NULL, transfer = NULL, matrix = NULL;
    switch (color[0]) {
        case 1: primaries = kCMFormatDescriptionColorPrimaries_ITU_R_709_2; break;
        case 5: primaries = kCMFormatDescriptionColorPrimaries_EBU_3213; break;
        case 6: primaries = kCMFormatDescriptionColorPrimaries_SMPTE_C; break;
        case 9: primaries = kCMFormatDescriptionColorPrimaries_ITU_R_2020; break;
        default: break;
    }
    switch (color[1]) {
        case 1: case 6: transfer = kCMFormatDescriptionTransferFunction_ITU_R_709_2; break;
        case 13: transfer = kCMFormatDescriptionTransferFunction_sRGB; break;
        case 14: case 15: transfer = kCMFormatDescriptionTransferFunction_ITU_R_2020; break;
        case 16: transfer = kCMFormatDescriptionTransferFunction_SMPTE_ST_2084_PQ; break;
        case 18: transfer = kCMFormatDescriptionTransferFunction_ITU_R_2100_HLG; break;
        default: break;
    }
    switch (color[2]) {
        case 1: matrix = kCMFormatDescriptionYCbCrMatrix_ITU_R_709_2; break;
        case 5: case 6: matrix = kCMFormatDescriptionYCbCrMatrix_ITU_R_601_4; break;
        case 9: case 10: matrix = kCMFormatDescriptionYCbCrMatrix_ITU_R_2020; break;
        default: break;
    }
    if (primaries) extensions[(__bridge NSString *)kCMFormatDescriptionExtension_ColorPrimaries] = (__bridge NSString *)primaries;
    if (transfer) extensions[(__bridge NSString *)kCMFormatDescriptionExtension_TransferFunction] = (__bridge NSString *)transfer;
    if (matrix) extensions[(__bridge NSString *)kCMFormatDescriptionExtension_YCbCrMatrix] = (__bridge NSString *)matrix;
}

/// `color`: the stream's three CICP codes for the format description, or null to leave them out.
void *nj_vt_create_av1(
    int32_t width,
    int32_t height,
    const uint8_t *av1c,
    size_t av1c_len,
    const uint8_t *color,
    uint32_t pixel_format,
    bool require_hw,
    NJVTOutputCallback cb,
    void *cb_ctx
) {
    @autoreleasepool {
        if (width <= 0 || height <= 0 || !av1c || av1c_len < 4) {
            return NULL;
        }
        NSData *av1cData = [NSData dataWithBytes:av1c length:av1c_len];
        NSDictionary *atoms = @{ @"av1C": av1cData };
        NSMutableDictionary *extensions = [NSMutableDictionary dictionaryWithObject:atoms
            forKey:(__bridge NSString *)kCMFormatDescriptionExtension_SampleDescriptionExtensionAtoms];
        if (color) {
            nj_vt_add_cicp_color(extensions, color);
        }
        CMVideoFormatDescriptionRef formatDesc = NULL;
        OSStatus status = CMVideoFormatDescriptionCreate(
            kCFAllocatorDefault,
            kCMVideoCodecType_AV1,
            width,
            height,
            (__bridge CFDictionaryRef)extensions,
            &formatDesc
        );
        if (status != noErr || !formatDesc) {
            if (formatDesc) CFRelease(formatDesc);
            return NULL;
        }
        return nj_vt_finish_session(formatDesc, pixel_format, require_hw, cb, cb_ctx);
    }
}

int32_t nj_vt_acceleration(void *session) {
    if (!session) {
        return NJVT_ACCELERATION_UNKNOWN;
    }
    return ((__bridge NJVTSession *)session)->acceleration;
}

int32_t nj_vt_decode(void *session, const uint8_t *data, size_t len, uint64_t pts_us) {
    @autoreleasepool {
        if (!session || !data || len == 0) {
            return (int32_t)kVTParameterErr;
        }
        NJVTSession *s = (__bridge NJVTSession *)session;
        if (!s->session || !s->formatDesc) {
            return (int32_t)kVTInvalidSessionErr;
        }
        CMBlockBufferRef block = NULL;
        OSStatus status = CMBlockBufferCreateWithMemoryBlock(
            kCFAllocatorDefault,
            NULL,
            len,
            kCFAllocatorDefault,
            NULL,
            0,
            len,
            0,
            &block
        );
        if (status != noErr || !block) {
            return (int32_t)status;
        }
        status = CMBlockBufferReplaceDataBytes(data, block, 0, len);
        if (status != noErr) {
            CFRelease(block);
            return (int32_t)status;
        }
        CMSampleTimingInfo timing;
        timing.duration = kCMTimeInvalid;
        timing.presentationTimeStamp = CMTimeMake((int64_t)pts_us, 1000000);
        timing.decodeTimeStamp = kCMTimeInvalid;
        size_t sampleSize = len;
        CMSampleBufferRef sample = NULL;
        status = CMSampleBufferCreateReady(
            kCFAllocatorDefault,
            block,
            s->formatDesc,
            1,
            1,
            &timing,
            1,
            &sampleSize,
            &sample
        );
        CFRelease(block);
        if (status != noErr || !sample) {
            return (int32_t)status;
        }
        // Not kVTDecodeFrame_1xRealTimePlayback: it allows "a low-power mode that can not decode
        // faster than 1x realtime" (VTErrors.h). On an Apple TV 4K with it, even a near-static 4K
        // HEVC stream took 14.4 ms a frame to decode at 60 fps and dropped frames. A stream wants
        // each frame as soon as it can be decoded.
        VTDecodeFrameFlags flags = kVTDecodeFrame_EnableAsynchronousDecompression;
        VTDecodeInfoFlags outFlags = 0;
        status = VTDecompressionSessionDecodeFrame(s->session, sample, flags, NULL, &outFlags);
        CFRelease(sample);
        return (int32_t)status;
    }
}

void *nj_vt_retain_pixel_buffer(void *pixel_buffer) {
    if (pixel_buffer) {
        CFRetain((CFTypeRef)pixel_buffer);
    }
    return pixel_buffer;
}

void nj_vt_pixel_buffer_size(void *pixel_buffer, int32_t *width, int32_t *height) {
    if (!pixel_buffer || !width || !height) {
        return;
    }
    *width = (int32_t)CVPixelBufferGetWidth((CVPixelBufferRef)pixel_buffer);
    *height = (int32_t)CVPixelBufferGetHeight((CVPixelBufferRef)pixel_buffer);
}

void nj_vt_pixel_buffer_clean_rect(void *pixel_buffer, int32_t *width, int32_t *height) {
    if (!pixel_buffer || !width || !height) {
        return;
    }
    CGRect clean = CVImageBufferGetCleanRect((CVImageBufferRef)pixel_buffer);
    *width = (int32_t)lround(clean.size.width);
    *height = (int32_t)lround(clean.size.height);
}

void nj_vt_pixel_buffer_color(
    void *pixel_buffer,
    int32_t *color_space,
    int32_t *color_range,
    int32_t *color_trc,
    int32_t *ten_bit,
    uint32_t *pixel_format
) {
    if (!pixel_buffer || !color_space || !color_range || !color_trc || !ten_bit || !pixel_format) {
        return;
    }
    CVPixelBufferRef pb = (CVPixelBufferRef)pixel_buffer;
    uint32_t fmt = (uint32_t)CVPixelBufferGetPixelFormatType(pb);
    *color_space = 0;
    *color_range = 0;
    *color_trc = 0;
    *ten_bit = -1;
    *pixel_format = fmt;

    CFTypeRef matrix = CVBufferCopyAttachment(pb, kCVImageBufferYCbCrMatrixKey, NULL);
    if (matrix) {
        if (CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_2020)) {
            *color_space = 9;
        } else if (CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_601_4)) {
            *color_space = 5;
        } else if (CFEqual(matrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2)) {
            *color_space = 1;
        }
        CFRelease(matrix);
    }
    if (*color_space == 0) {
        CFTypeRef primaries = CVBufferCopyAttachment(pb, kCVImageBufferColorPrimariesKey, NULL);
        if (primaries) {
            if (CFEqual(primaries, kCVImageBufferColorPrimaries_ITU_R_2020)) {
                *color_space = 9;
            } else if (CFEqual(primaries, kCVImageBufferColorPrimaries_SMPTE_C)
                || CFEqual(primaries, kCVImageBufferColorPrimaries_EBU_3213)) {
                *color_space = 5;
            } else if (CFEqual(primaries, kCVImageBufferColorPrimaries_ITU_R_709_2)) {
                *color_space = 1;
            }
            CFRelease(primaries);
        }
    }

    CFTypeRef transfer = CVBufferCopyAttachment(pb, kCVImageBufferTransferFunctionKey, NULL);
    if (transfer) {
        if (CFEqual(transfer, kCVImageBufferTransferFunction_SMPTE_ST_2084_PQ)) {
            *color_trc = 16;
        } else if (CFEqual(transfer, kCVImageBufferTransferFunction_ITU_R_2100_HLG)) {
            *color_trc = 18;
        } else if (CFEqual(transfer, kCVImageBufferTransferFunction_ITU_R_2020)) {
            *color_trc = 14;
        } else if (CFEqual(transfer, kCVImageBufferTransferFunction_sRGB)) {
            *color_trc = 13;
        } else if (CFEqual(transfer, kCVImageBufferTransferFunction_Linear)) {
            *color_trc = 8;
        } else if (CFEqual(transfer, kCVImageBufferTransferFunction_ITU_R_709_2)) {
            *color_trc = 1;
        }
        CFRelease(transfer);
    }

    switch (fmt) {
        case 0x34323066u: // '420f'
        case 0x34343466u: // '444f'
            *color_range = 2;
            *ten_bit = 0;
            break;
        case 0x34323076u: // '420v'
        case 0x34343476u: // '444v'
            *color_range = 1;
            *ten_bit = 0;
            break;
        case 0x78663230u: // 'xf20'
        case 0x78663434u: // 'xf44'
            *color_range = 2;
            *ten_bit = 1;
            break;
        case 0x78343230u: // 'x420'
        case 0x78343434u: // 'x444'
            *color_range = 1;
            *ten_bit = 1;
            break;
        default:
            break;
    }
}

void nj_vt_release_pixel_buffer(void *pixel_buffer) {
    if (pixel_buffer) {
        CFRelease((CFTypeRef)pixel_buffer);
    }
}

void nj_vt_destroy(void *session) {
    @autoreleasepool {
        if (!session) {
            return;
        }
        NJVTSession *s = (__bridge NJVTSession *)session;
        if (s->session) {
            VTDecompressionSessionWaitForAsynchronousFrames(s->session);
            VTDecompressionSessionInvalidate(s->session);
            CFRelease(s->session);
            s->session = NULL;
        }
        if (s->formatDesc) {
            CFRelease(s->formatDesc);
            s->formatDesc = NULL;
        }
        s->callback = NULL;
        s->callbackCtx = NULL;
        (void)CFBridgingRelease(session);
    }
}
