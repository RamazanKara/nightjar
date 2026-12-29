// Frame generation's work on Metal (docs/designs/42-frame-generation.md): runs a list of compute
// passes over a table of textures. Which passes, on what and when is decided in Rust
// (`frame_gen_metal.rs`). Compiled with `-fobjc-arc -Wall -Werror`.
//
// Two queues: searches go on one of our own, behind the picture that was just shown, and drawing goes
// on SDL's, so that SDL's own draw of the picture that was made here comes after it without a wait.

#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurfaceRef.h>
#import <Metal/Metal.h>
#import <QuartzCore/CAMetalLayer.h>
#import <QuartzCore/QuartzCore.h>
#include <os/lock.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

// The table: textures of our own, then the planes of the pictures a list reads and writes.
#define NJ_FG_TEXTURES 48
#define NJ_FG_READ 48
#define NJ_FG_WRITE 50
#define NJ_FG_TABLE 52
#define NJ_FG_PIPELINES 24
#define NJ_FG_INPUTS 4

// The format of one plane, or 0.
static MTLPixelFormat nj_fg_plane_format(OSType format, size_t plane) {
    switch (format) {
        case 0x34323076u: // '420v'
        case 0x34323066u: // '420f'
        case 0x34343476u: // '444v'
        case 0x34343466u: // '444f'
            return plane == 0 ? MTLPixelFormatR8Unorm : MTLPixelFormatRG8Unorm;
        case 0x78343230u: // 'x420'
        case 0x78663230u: // 'xf20'
        case 0x78343434u: // 'x444'
        case 0x78663434u: // 'xf44'
            return plane == 0 ? MTLPixelFormatR16Unorm : MTLPixelFormatRG16Unorm;
        default:
            return MTLPixelFormatInvalid;
    }
}

@interface NJFrameGen : NSObject {
@public
    __strong id<MTLDevice> device;
    __strong id<MTLCommandQueue> search;
    // SDL's queue, or our own without one (tests).
    __strong id<MTLCommandQueue> draw;
    __strong id<MTLSamplerState> linear;
    __strong id<MTLComputePipelineState> pipelines[NJ_FG_PIPELINES];
    __strong id<MTLTexture> textures[NJ_FG_TEXTURES];
    uint32_t pipelineCount;
    CVMetalTextureCacheRef cache;
    os_unfair_lock cacheLock;
    unsigned int cacheFrames;
}
@end

@implementation NJFrameGen
- (void)dealloc {
    if (cache) {
        CFRelease(cache);
        cache = NULL;
    }
}
@end

static void nj_fg_say(char *why, size_t room, NSString *text) {
    if (why && room > 0) {
        strlcpy(why, text.UTF8String ?: "", room);
    }
}

// Work for the device of `layer` (the system's own without one), drawing on `shared_queue`.
void *nj_fg_new(void *layer, void *shared_queue) {
    @autoreleasepool {
        NJFrameGen *s = [NJFrameGen new];
        id<MTLCommandQueue> shared = shared_queue ? (__bridge id<MTLCommandQueue>)shared_queue : nil;
        s->device = shared ? shared.device
            : layer ? ((__bridge CAMetalLayer *)layer).device
                    : MTLCreateSystemDefaultDevice();
        if (!s->device) {
            return NULL;
        }
        s->search = [s->device newCommandQueue];
        s->search.label = @"Nightjar frame generation";
        s->draw = shared ?: [s->device newCommandQueue];
        MTLSamplerDescriptor *d = [MTLSamplerDescriptor new];
        d.minFilter = MTLSamplerMinMagFilterLinear;
        d.magFilter = MTLSamplerMinMagFilterLinear;
        d.mipFilter = MTLSamplerMipFilterNearest;
        d.sAddressMode = MTLSamplerAddressModeClampToEdge;
        d.tAddressMode = MTLSamplerAddressModeClampToEdge;
        s->linear = [s->device newSamplerStateWithDescriptor:d];
        s->cacheLock = OS_UNFAIR_LOCK_INIT;
        s->cacheFrames = 0;
        if (CVMetalTextureCacheCreate(NULL, NULL, s->device, NULL, &s->cache) != kCVReturnSuccess) {
            s->cache = NULL;
        }
        return s->search && s->draw && s->linear ? (__bridge_retained void *)s : NULL;
    }
}

// Compiles `entry` of the Metal source, which takes a while: not for the presenting thread. Its number,
// or -1 with the reason in `why`.
int32_t nj_fg_pipeline(void *context, const char *source, size_t length, const char *entry, char *why,
                       size_t room) {
    if (!context || !source || !entry) {
        return -1;
    }
    @autoreleasepool {
        NJFrameGen *s = (__bridge NJFrameGen *)context;
        if (s->pipelineCount >= NJ_FG_PIPELINES) {
            nj_fg_say(why, room, @"too many shaders");
            return -1;
        }
        NSString *text = [[NSString alloc] initWithBytes:source length:length encoding:NSUTF8StringEncoding];
        NSError *error = nil;
        id<MTLLibrary> library = text ? [s->device newLibraryWithSource:text options:nil error:&error] : nil;
        id<MTLFunction> function = [library newFunctionWithName:@(entry)];
        if (!function) {
            nj_fg_say(why, room, error.localizedDescription ?: @"no such entry point");
            return -1;
        }
        id<MTLComputePipelineState> pipeline = [s->device newComputePipelineStateWithFunction:function
                                                                                        error:&error];
        if (!pipeline) {
            nj_fg_say(why, room, error.localizedDescription ?: @"no pipeline");
            return -1;
        }
        s->pipelines[s->pipelineCount] = pipeline;
        return (int32_t)s->pipelineCount++;
    }
}

// Texture `index` of the table: R8 (`bytes` 1) or RGBA16F (8), with `mips` levels.
bool nj_fg_texture(void *context, uint32_t index, uint32_t bytes, uint32_t width, uint32_t height,
                   uint32_t mips, bool readable) {
    if (!context || index >= NJ_FG_TEXTURES || width == 0 || height == 0 || mips == 0) {
        return false;
    }
    @autoreleasepool {
        NJFrameGen *s = (__bridge NJFrameGen *)context;
        MTLTextureDescriptor *d = [MTLTextureDescriptor
            texture2DDescriptorWithPixelFormat:bytes == 1 ? MTLPixelFormatR8Unorm : MTLPixelFormatRGBA16Float
                                         width:width
                                        height:height
                                     mipmapped:NO];
        d.mipmapLevelCount = mips;
        d.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite
            | (mips > 1 ? MTLTextureUsageRenderTarget : 0);
#if TARGET_OS_IPHONE
        d.storageMode = readable ? MTLStorageModeShared : MTLStorageModePrivate;
#else
        // An Intel Mac's own graphics card has no shared textures.
        d.storageMode = !readable ? MTLStorageModePrivate
            : s->device.hasUnifiedMemory ? MTLStorageModeShared
                                         : MTLStorageModeManaged;
#endif
        s->textures[index] = [s->device newTextureWithDescriptor:d];
        return s->textures[index] != nil;
    }
}

// Fills (`write`) or reads level 0 of a `readable` texture that no list in work uses.
bool nj_fg_bytes(void *context, uint32_t index, void *bytes, size_t row, bool write) {
    if (!context || index >= NJ_FG_TEXTURES || !bytes) {
        return false;
    }
    @autoreleasepool {
        NJFrameGen *s = (__bridge NJFrameGen *)context;
        id<MTLTexture> t = s->textures[index];
        if (!t || t.storageMode == MTLStorageModePrivate) {
            return false;
        }
        MTLRegion all = MTLRegionMake2D(0, 0, t.width, t.height);
        if (write) {
            [t replaceRegion:all mipmapLevel:0 withBytes:bytes bytesPerRow:row];
        } else {
            [t getBytes:bytes bytesPerRow:row fromRegion:all mipmapLevel:0];
        }
        return true;
    }
}

typedef struct {
    // A shader's number, NJ_FG_MIPS or NJ_FG_FETCH.
    int32_t pipeline;
    // Table entries, up to a -1. The shader numbers its output after them.
    int32_t inputs[NJ_FG_INPUTS];
    int32_t output;
    uint32_t groups[2];
    // The shader's 64 threads a group: 8 x 8, or in a row.
    uint32_t in_a_row;
    uint32_t constants[8];
} NJFrameGenPass;

// Makes the output's smaller levels from its first.
#define NJ_FG_MIPS (-2)
// Makes a `readable` output's bytes readable where the card has memory of its own.
#define NJ_FG_FETCH (-3)

// `ok` is false when the GPU gave up. `gpu_ms` is what the list took there.
typedef void (*NJFrameGenDone)(void *answer, bool ok, double gpu_ms);

static CVMetalTextureRef nj_fg_wrap(NJFrameGen *s, CVPixelBufferRef buffer, size_t plane, bool write,
                                    id<MTLTexture> __strong *outTexture) {
    *outTexture = nil;
    if (!buffer || plane >= CVPixelBufferGetPlaneCount(buffer)) {
        return NULL;
    }
    MTLPixelFormat format = nj_fg_plane_format(CVPixelBufferGetPixelFormatType(buffer), plane);
    IOSurfaceRef surface = CVPixelBufferGetIOSurface(buffer);
    if (format == MTLPixelFormatInvalid || !surface) {
        return NULL;
    }
    size_t width = CVPixelBufferGetWidthOfPlane(buffer, plane);
    size_t height = CVPixelBufferGetHeightOfPlane(buffer, plane);
    if (s->cache) {
        NSDictionary *attrs = write
            ? @{ (__bridge NSString *)kCVMetalTextureUsage : @(MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite) }
            : nil;
        CVMetalTextureRef cvTex = NULL;
        os_unfair_lock_lock(&s->cacheLock);
        CVReturn ret = CVMetalTextureCacheCreateTextureFromImage(
            NULL, s->cache, buffer, (__bridge CFDictionaryRef)attrs, format, width, height, plane, &cvTex);
        os_unfair_lock_unlock(&s->cacheLock);
        if (ret == kCVReturnSuccess && cvTex) {
            id<MTLTexture> tex = CVMetalTextureGetTexture(cvTex);
            if (tex) {
                *outTexture = tex;
                return cvTex;
            }
            CFRelease(cvTex);
        }
    }
    MTLTextureDescriptor *d = [MTLTextureDescriptor
        texture2DDescriptorWithPixelFormat:format
                                     width:width
                                    height:height
                                 mipmapped:NO];
    d.usage = MTLTextureUsageShaderRead | (write ? MTLTextureUsageShaderWrite : 0);
#if !TARGET_OS_IPHONE
    d.storageMode = s->device.hasUnifiedMemory ? MTLStorageModeShared : MTLStorageModeManaged;
#endif
    *outTexture = [s->device newTextureWithDescriptor:d iosurface:surface plane:plane];
    return NULL;
}

// Runs `passes` in order, reading the planes of `read` and writing those of `write` (CVPixelBuffers,
// or NULL). Adjacent compute passes share one serial `MTLComputeCommandEncoder` (which automatically
// tracks Metal texture hazards) and only split around `NJ_FG_MIPS`/`NJ_FG_FETCH` blit passes.
// With true returned `done` is called once with `answer`, on a thread of Metal's; else never.
bool nj_fg_run(void *context, bool drawing, const NJFrameGenPass *passes, size_t count, void *read,
               void *write, NJFrameGenDone done, void *answer) {
    if (!context || !passes || count == 0 || !done) {
        return false;
    }
    @autoreleasepool {
        NJFrameGen *s = (__bridge NJFrameGen *)context;
        CVPixelBufferRef from = (CVPixelBufferRef)read;
        CVPixelBufferRef to = (CVPixelBufferRef)write;
        __strong id<MTLTexture> planes[NJ_FG_TABLE - NJ_FG_TEXTURES] = { nil, nil, nil, nil };
        CVMetalTextureRef cvPlanes[NJ_FG_TABLE - NJ_FG_TEXTURES] = {
            nj_fg_wrap(s, from, 0, false, &planes[0]),
            nj_fg_wrap(s, from, 1, false, &planes[1]),
            nj_fg_wrap(s, to, 0, true, &planes[2]),
            nj_fg_wrap(s, to, 1, true, &planes[3]),
        };
        id<MTLCommandBuffer> command = [drawing ? s->draw : s->search commandBuffer];
        if (!command) {
            for (int k = 0; k < 4; k++) if (cvPlanes[k]) CFRelease(cvPlanes[k]);
            return false;
        }
        id<MTLComputeCommandEncoder> e = nil;
        int32_t boundPipeline = -1;
        bool ok = true;
        for (size_t i = 0; i < count; i++) {
            const NJFrameGenPass *pass = &passes[i];
            id<MTLTexture> output = nil;
            if (pass->output >= 0 && pass->output < NJ_FG_TABLE) {
                output = pass->output < NJ_FG_TEXTURES ? s->textures[pass->output]
                                                       : planes[pass->output - NJ_FG_TEXTURES];
            }
            if (!output) {
                ok = false;
                break;
            }
            if (pass->pipeline == NJ_FG_MIPS || pass->pipeline == NJ_FG_FETCH) {
                if (e) {
                    [e endEncoding];
                    e = nil;
                    boundPipeline = -1;
                }
                id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
                if (!blit) {
                    ok = false;
                    break;
                }
                if (pass->pipeline == NJ_FG_MIPS) {
                    [blit generateMipmapsForTexture:output];
                }
#if !TARGET_OS_IPHONE
                else if (output.storageMode == MTLStorageModeManaged) {
                    [blit synchronizeResource:output];
                }
#endif
                [blit endEncoding];
                continue;
            }
            if (pass->pipeline < 0 || (uint32_t)pass->pipeline >= s->pipelineCount) {
                ok = false;
                break;
            }
            id<MTLTexture> inputs[NJ_FG_INPUTS] = { nil, nil, nil, nil };
            NSUInteger reads = 0;
            for (; reads < NJ_FG_INPUTS && pass->inputs[reads] >= 0; reads++) {
                int32_t at = pass->inputs[reads];
                inputs[reads] = at < NJ_FG_TEXTURES ? s->textures[at]
                    : at < NJ_FG_TABLE             ? planes[at - NJ_FG_TEXTURES]
                                                   : nil;
                if (!inputs[reads]) {
                    ok = false;
                    break;
                }
            }
            if (!ok) {
                break;
            }
            if (!e) {
                e = [command computeCommandEncoder];
                if (!e) {
                    ok = false;
                    break;
                }
                // Bind the shared linear sampler once per encoder; the shaders number a sampler
                // for every texture they sample.
                for (NSUInteger k = 0; k < NJ_FG_INPUTS; k++) {
                    [e setSamplerState:s->linear atIndex:k];
                }
                boundPipeline = -1;
            }
            if (boundPipeline != pass->pipeline) {
                [e setComputePipelineState:s->pipelines[pass->pipeline]];
                boundPipeline = pass->pipeline;
            }
            for (NSUInteger k = 0; k < reads; k++) {
                [e setTexture:inputs[k] atIndex:k];
            }
            [e setTexture:output atIndex:reads];
            [e setBytes:pass->constants length:sizeof(pass->constants) atIndex:0];
            [e dispatchThreadgroups:MTLSizeMake(pass->groups[0], pass->groups[1], 1)
              threadsPerThreadgroup:pass->in_a_row ? MTLSizeMake(64, 1, 1) : MTLSizeMake(8, 8, 1)];
        }
        if (e) {
            [e endEncoding];
            e = nil;
        }
        if (!ok) {
            for (int k = 0; k < 4; k++) if (cvPlanes[k]) CFRelease(cvPlanes[k]);
            return false;
        }
        if (from) {
            CVPixelBufferRetain(from);
        }
        if (to) {
            CVPixelBufferRetain(to);
        }
        CVMetalTextureRef c0 = cvPlanes[0];
        CVMetalTextureRef c1 = cvPlanes[1];
        CVMetalTextureRef c2 = cvPlanes[2];
        CVMetalTextureRef c3 = cvPlanes[3];
        // `s` stays alive with its textures until the GPU is done.
        [command addCompletedHandler:^(id<MTLCommandBuffer> finished) {
            bool completed = finished.status == MTLCommandBufferStatusCompleted;
            if (!completed) {
                NSLog(@"Nightjar frame generation: %@", finished.error);
            }
            if (c0) CFRelease(c0);
            if (c1) CFRelease(c1);
            if (c2) CFRelease(c2);
            if (c3) CFRelease(c3);
            if (from) {
                CVPixelBufferRelease(from);
            }
            if (to) {
                CVPixelBufferRelease(to);
            }
            (void)s;
            done(answer, completed, (finished.GPUEndTime - finished.GPUStartTime) * 1000.0);
        }];
        [command commit];
        if (s->cache) {
            os_unfair_lock_lock(&s->cacheLock);
            if (++s->cacheFrames >= 120) {
                s->cacheFrames = 0;
                CVMetalTextureCacheFlush(s->cache, 0);
            }
            os_unfair_lock_unlock(&s->cacheLock);
        }
        return true;
    }
}

void nj_fg_free(void *context) {
    @autoreleasepool {
        if (context) {
            (void)CFBridgingRelease(context);
        }
    }
}

// A picture the GPU can draw into and SDL and VideoToolbox can read, retained for the caller.
void *nj_fg_picture(uint32_t format, uint32_t width, uint32_t height) {
    @autoreleasepool {
        CVPixelBufferRef buffer = NULL;
        NSDictionary *attributes = @{
            (id)kCVPixelBufferIOSurfacePropertiesKey : @{},
            (id)kCVPixelBufferMetalCompatibilityKey : @YES,
        };
        if (CVPixelBufferCreate(NULL, width, height, format, (__bridge CFDictionaryRef)attributes, &buffer)
            != kCVReturnSuccess) {
            return NULL;
        }
        return buffer;
    }
}

// The size and format of a picture, false for one whose planes the passes cannot use.
bool nj_fg_describe(void *picture, uint32_t *format, uint32_t *width, uint32_t *height) {
    CVPixelBufferRef buffer = (CVPixelBufferRef)picture;
    if (!buffer || !format || !width || !height || CVPixelBufferGetPlaneCount(buffer) != 2
        || !CVPixelBufferGetIOSurface(buffer)) {
        return false;
    }
    *format = CVPixelBufferGetPixelFormatType(buffer);
    *width = (uint32_t)CVPixelBufferGetWidth(buffer);
    *height = (uint32_t)CVPixelBufferGetHeight(buffer);
    return nj_fg_plane_format(*format, 0) != MTLPixelFormatInvalid;
}

// Copies rows of `row` bytes into (`write`) or out of a plane of a picture no list in work uses.
bool nj_fg_plane(void *picture, uint32_t plane, uint8_t *bytes, size_t row, size_t rows, bool write) {
    CVPixelBufferRef buffer = (CVPixelBufferRef)picture;
    if (!buffer || !bytes || plane >= CVPixelBufferGetPlaneCount(buffer)
        || rows > CVPixelBufferGetHeightOfPlane(buffer, plane)
        || row > CVPixelBufferGetBytesPerRowOfPlane(buffer, plane)) {
        return false;
    }
    CVPixelBufferLockFlags how = write ? 0 : kCVPixelBufferLock_ReadOnly;
    if (CVPixelBufferLockBaseAddress(buffer, how) != kCVReturnSuccess) {
        return false;
    }
    uint8_t *base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane);
    size_t stride = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane);
    for (size_t y = 0; base && y < rows; y++) {
        if (write) {
            memcpy(base + y * stride, bytes + y * row, row);
        } else {
            memcpy(bytes + y * row, base + y * stride, row);
        }
    }
    CVPixelBufferUnlockBaseAddress(buffer, how);
    return base != NULL;
}
