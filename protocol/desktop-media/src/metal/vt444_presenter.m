// Metal biplanar 4:4:4 presenter for direct VideoToolbox pictures: converts a native
// 4:4:4 biplanar CVPixelBuffer (`444v`/`444f` 8-bit, `x444`/`xf44` 10-bit) through
// CVMetalTextureCache into BGRA IOSurface ring slots that SDL's Metal renderer then
// textures, like MetalFX's conversion (`src/stream/metalfx.m`) without its scaler.
// Both planes are read at integer pixel coordinates `xy` (full 4:4:4 resolution is
// verified at draw time): no sampler filtering or redundant normalized conversion. SDR only —
// the caller refuses HDR pictures before this runs. One context per Metal device, kept for the
// process (evicted if the GPU reports an error so a later session gets a fresh presenter),
// presenting on SDL's shared command queue when it is offered (async, same-queue FIFO before
// SDL's draw) and on a private waited queue otherwise.
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurfaceRef.h>
#include <stdatomic.h>

#define NJ_RING 4

@interface NJVt444Presenter : NSObject {
@public
    CVPixelBufferRef ring[NJ_RING];
    __strong id<MTLTexture> targets[NJ_RING];
    __strong id<MTLCommandBuffer> inFlight[NJ_RING];
    BOOL sharedQueue;
    int next;
    int outWidth;
    int outHeight;
    unsigned int frames;
    _Atomic bool gpuError;
}
@property id<MTLDevice> device;
@property id<MTLCommandQueue> queue;
@property id<MTLComputePipelineState> convert;
@property CVMetalTextureCacheRef cache;
@end

@implementation NJVt444Presenter
- (void)dealloc {
    // Evicted presenters are drained on the render thread before release; never wait on
    // command buffers here because ARC may run `dealloc` on Metal's serial completion queue.
    for (int i = 0; i < NJ_RING; i++) {
        inFlight[i] = nil;
        targets[i] = nil;
        if (ring[i]) {
            CFRelease(ring[i]);
            ring[i] = NULL;
        }
    }
    if (_cache) {
        CFRelease(_cache);
        _cache = NULL;
    }
}
@end

// Parameters are the conversion constants `vt444_kernel_parameters` computes (luma and
// chroma offset/scale, then the matrix coefficients), followed by a third float4 whose x
// component flags BT.2020 SDR (inverting the BT.2020 10-bit OETF, converting BT.2020
// primaries to BT.709, and encoding sRGB for the BGRA8 sRGB output). Its y component
// enables dithering for ten-bit input, after that color conversion.
static MTLSize nj_vt444_threadgroup_size(id<MTLComputePipelineState> pipeline) {
    NSUInteger width = pipeline.threadExecutionWidth;
    if (width == 0) {
        width = 8;
    }
    NSUInteger maxThreads = pipeline.maxTotalThreadsPerThreadgroup;
    if (maxThreads > 256) {
        maxThreads = 256;
    }
    if (width > maxThreads) {
        width = maxThreads;
    }
    NSUInteger height = maxThreads / width;
    if (height == 0) {
        height = 1;
    }
    return MTLSizeMake(width, height, 1);
}

static id<MTLComputePipelineState> nj_vt444_pipeline(id<MTLDevice> device) {
    NSString *source = @"#include <metal_stdlib>\nusing namespace metal;\n"
    // Same 4x4 pattern as pyrowave.hlsl, at the final BGRA8 write.
    "constant uchar bayer[16]={0,8,2,10,12,4,14,6,3,11,1,9,15,7,13,5};"
    "float3 dither8(float3 rgb,uint2 xy) {"
    "float phase=(float(bayer[(xy.y&3u)*4u+(xy.x&3u)])+0.5f)/16.0f;"
    "return saturate(rgb+(phase-0.5f)/255.0f);}"
    "kernel void vt444_yuv(texture2d<float, access::read> y [[texture(0)]], texture2d<float, access::read> cbcr [[texture(1)]], texture2d<float, access::write> rgb [[texture(2)]], constant float4 *p [[buffer(0)]], uint2 xy [[thread_position_in_grid]]) {"
    "if (xy.x >= rgb.get_width() || xy.y >= rgb.get_height()) return;"
    "float l=(y.read(xy).r-p[0].x)*p[0].y; float2 c=(cbcr.read(xy).rg-p[0].z)*p[0].w;"
    "float3 v=saturate(float3(l+p[1].x*c.y,l+p[1].y*c.x+p[1].z*c.y,l+p[1].w*c.x));"
    "if (p[2].x != 0.0f) {"
    "float3 lin=select(pow((v+0.0992968268f)/1.0992968268f,float3(1.0f/0.45f)),v/4.5f,v<=0.081242858f);"
    "float3 r709=float3(dot(lin,float3(1.660491f,-0.587641f,-0.072850f)),dot(lin,float3(-0.124550f,1.132900f,-0.008349f)),dot(lin,float3(-0.018151f,-0.100579f,1.118730f)));"
    "v=saturate(select(1.055f*pow(max(r709,float3(0.0f)),float3(1.0f/2.4f))-0.055f,r709*12.92f,r709<=0.0031308f));}"
    "if (p[2].y != 0.0f) v=dither8(v,xy);"
    "rgb.write(float4(v,1.0f),xy);}";
    NSError *error = nil;
    id<MTLLibrary> library = [device newLibraryWithSource:source options:nil error:&error];
    if (!library) { NSLog(@"Nightjar VT444 presenter: %@", error); return nil; }
    id<MTLComputePipelineState> pipeline = [device newComputePipelineStateWithFunction:[library newFunctionWithName:@"vt444_yuv"] error:&error];
    if (!pipeline) { NSLog(@"Nightjar VT444 presenter: %@", error); return nil; }
    return pipeline;
}

static NSLock *nj_vt444_lock = nil;

static NSMutableDictionary<NSNumber *, NJVt444Presenter *> *nj_vt444_contexts(void) {
    static NSMutableDictionary<NSNumber *, NJVt444Presenter *> *contexts;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        contexts = [NSMutableDictionary new];
        nj_vt444_lock = [NSLock new];
    });
    return contexts;
}

static void nj_vt444_drain(NJVt444Presenter *s) {
    if (!s) return;
    for (int i = 0; i < NJ_RING; i++) {
        id<MTLCommandBuffer> cb = s->inFlight[i];
        s->inFlight[i] = nil;
        if (cb) {
            [cb waitUntilCompleted];
        }
    }
}

// Called on the presenting thread, between draws. Keep the queue and compiled shader.
static void nj_vt444_clear_ring(NJVt444Presenter *s) {
    nj_vt444_drain(s);
    for (int i = 0; i < NJ_RING; i++) {
        s->targets[i] = nil;
        if (s->ring[i]) {
            CFRelease(s->ring[i]);
            s->ring[i] = NULL;
        }
    }
    s->next = s->outWidth = s->outHeight = 0;
    s->frames = 0;
    CVMetalTextureCacheFlush(s.cache, 0);
}

void nj_vt444_release_ring(void) {
    @autoreleasepool {
        NSMutableDictionary *contexts = nj_vt444_contexts();
        [nj_vt444_lock lock];
        NSArray *presenters = contexts.allValues;
        [nj_vt444_lock unlock];
        for (NJVt444Presenter *s in presenters) {
            nj_vt444_clear_ring(s);
        }
    }
}

static void nj_vt444_evict(NJVt444Presenter *failed) {
    if (!failed || !failed.device) return;
    NSMutableDictionary<NSNumber *, NJVt444Presenter *> *contexts = nj_vt444_contexts();
    NSNumber *key = @(failed.device.registryID);
    NJVt444Presenter *evicted = nil;
    [nj_vt444_lock lock];
    if (contexts[key] == failed) {
        evicted = contexts[key];
        [contexts removeObjectForKey:key];
    }
    [nj_vt444_lock unlock];
    nj_vt444_drain(evicted);
}

// The context of `device`, made on first use (evicting and draining outside the lock any
// previously faulted entry or entry whose queue is replaced when SDL offers a different shared queue).
// Nil when the device has no conversion pipeline or texture cache.
static NJVt444Presenter *nj_vt444_context_for(id<MTLDevice> device, id<MTLCommandQueue> sharedQueue) {
    if (!device) return nil;
    NSMutableDictionary<NSNumber *, NJVt444Presenter *> *contexts = nj_vt444_contexts();
    NSNumber *key = @(device.registryID);
    NJVt444Presenter *evicted = nil;
    [nj_vt444_lock lock];
    NJVt444Presenter *ctx = contexts[key];
    if (ctx && (atomic_load(&ctx->gpuError) || (sharedQueue && ctx.queue != sharedQueue))) {
        evicted = ctx;
        [contexts removeObjectForKey:key];
        ctx = nil;
    }
    if (!ctx) {
        NJVt444Presenter *made = [NJVt444Presenter new];
        made.device = device;
        made.queue = sharedQueue ?: [device newCommandQueue];
        made->sharedQueue = sharedQueue != nil;
        atomic_init(&made->gpuError, false);
        made.convert = nj_vt444_pipeline(device);
        CVMetalTextureCacheRef cache = NULL;
        if (made.convert && CVMetalTextureCacheCreate(NULL, NULL, device, NULL, &cache) == kCVReturnSuccess) {
            made.cache = cache;
            contexts[key] = made;
            ctx = made;
        }
    }
    [nj_vt444_lock unlock];
    nj_vt444_drain(evicted);
    return ctx;
}

// One BGRA IOSurface output image and its Metal texture, for the kernel to write and
// SDL's Metal renderer to sample.
static bool nj_vt444_output(NJVt444Presenter *s, int slot, int width, int height) {
    CVPixelBufferRef b = NULL;
    NSDictionary *attributes = @{(id)kCVPixelBufferIOSurfacePropertiesKey:@{}, (id)kCVPixelBufferMetalCompatibilityKey:@YES};
    if (CVPixelBufferCreate(NULL, width, height, kCVPixelFormatType_32BGRA, (__bridge CFDictionaryRef)attributes, &b) != kCVReturnSuccess) return false;
    MTLTextureDescriptor *d = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:width height:height mipmapped:NO];
    d.usage = MTLTextureUsageShaderRead | MTLTextureUsageShaderWrite;
    id<MTLTexture> t = [s.device newTextureWithDescriptor:d iosurface:CVPixelBufferGetIOSurface(b) plane:0];
    if (!t) { CFRelease(b); return false; }
    s->ring[slot] = b;
    s->targets[slot] = t;
    return true;
}

// Converts `pixel_buffer` (a native 4:4:4 biplanar buffer) into the next ring slot and
// returns 0 with the slot's buffer in `out_slot_buffer` (owned by the ring until the
// slot is reused; the caller must not release it), or -1 when the picture is not a
// supported 4:4:4 buffer or the conversion cannot be made.
int nj_vt444_draw(void *metal_layer, void *shared_queue, void *pixel_buffer, const float *parameters, bool bt2020, void **out_slot_buffer) {
    if (!pixel_buffer || !parameters || !out_slot_buffer) return -1;
    @autoreleasepool {
        CVPixelBufferRef buffer = (CVPixelBufferRef)pixel_buffer;
        if (CVPixelBufferGetPlaneCount(buffer) != 2) return -1;
        bool ten = false;
        switch (CVPixelBufferGetPixelFormatType(buffer)) {
            case 0x34343466u: // '444f'
            case 0x34343476u: // '444v'
                break;
            case 0x78663434u: // 'xf44'
            case 0x78343434u: // 'x444'
                ten = true;
                break;
            default:
                return -1;
        }
        id<MTLDevice> device = metal_layer ? ((__bridge CAMetalLayer *)metal_layer).device : nil;
        if (!device) device = MTLCreateSystemDefaultDevice();
        id<MTLCommandQueue> queue = shared_queue ? (__bridge id<MTLCommandQueue>)shared_queue : nil;
        NJVt444Presenter *s = nj_vt444_context_for(device, queue);
        if (!s || !s.cache || !s.convert || !s.queue) return -1;
        if (atomic_load(&s->gpuError)) {
            nj_vt444_evict(s);
            return -1;
        }
        int width = (int)CVPixelBufferGetWidthOfPlane(buffer, 0);
        int height = (int)CVPixelBufferGetHeightOfPlane(buffer, 0);
        if (width <= 0 || height <= 0) return -1;
        if ((int)CVPixelBufferGetWidthOfPlane(buffer, 1) != width
            || (int)CVPixelBufferGetHeightOfPlane(buffer, 1) != height) {
            return -1;
        }
        // A new size retires the ring behind its queued conversions.
        if ((s->outWidth != 0 || s->outHeight != 0) && (s->outWidth != width || s->outHeight != height)) {
            nj_vt444_clear_ring(s);
        }
        s->outWidth = width;
        s->outHeight = height;
        CVMetalTextureRef planes[2] = {NULL, NULL};
        int slot = s->next;
        int result = -1;
        if (s->inFlight[slot]) {
            id<MTLCommandBuffer> cb = s->inFlight[slot];
            s->inFlight[slot] = nil;
            [cb waitUntilCompleted];
        }
        for (int i = 0; i < 2; i++) {
            MTLPixelFormat f = i ? (ten ? MTLPixelFormatRG16Unorm : MTLPixelFormatRG8Unorm)
                : (ten ? MTLPixelFormatR16Unorm : MTLPixelFormatR8Unorm);
            if (CVMetalTextureCacheCreateTextureFromImage(
                    NULL, s.cache, buffer, NULL, f,
                    CVPixelBufferGetWidthOfPlane(buffer, i),
                    CVPixelBufferGetHeightOfPlane(buffer, i), i, &planes[i]) != kCVReturnSuccess) {
                goto cleanup;
            }
        }
        if (!s->ring[slot] && !nj_vt444_output(s, slot, width, height)) {
            goto cleanup;
        }
        {
            id<MTLCommandBuffer> command = [s.queue commandBuffer];
            if (!command) {
                goto cleanup;
            }
            id<MTLComputeCommandEncoder> e = [command computeCommandEncoder];
            if (!e) {
                goto cleanup;
            }
            [e setComputePipelineState:s.convert];
            [e setTexture:CVMetalTextureGetTexture(planes[0]) atIndex:0];
            [e setTexture:CVMetalTextureGetTexture(planes[1]) atIndex:1];
            [e setTexture:s->targets[slot] atIndex:2];
            float params[12] = {
                parameters[0], parameters[1], parameters[2], parameters[3],
                parameters[4], parameters[5], parameters[6], parameters[7],
                bt2020 ? 1.0f : 0.0f, ten ? 1.0f : 0.0f, 0.0f, 0.0f
            };
            [e setBytes:params length:sizeof(params) atIndex:0];
            [e dispatchThreads:MTLSizeMake(width, height, 1)
                 threadsPerThreadgroup:nj_vt444_threadgroup_size(s.convert)];
            [e endEncoding];
            if (s->sharedQueue) {
                // Same-queue FIFO orders this before SDL's draw of the slot; the input
                // buffer and plane textures are retained until the GPU is done with them.
                CFRetain(buffer);
                CVMetalTextureRef p0 = planes[0];
                CVMetalTextureRef p1 = planes[1];
                planes[0] = NULL;
                planes[1] = NULL;
                __weak NJVt444Presenter *weakSelf = s;
                [command addCompletedHandler:^(id<MTLCommandBuffer> cb) {
                    CFRelease(p0);
                    CFRelease(p1);
                    CFRelease(buffer);
                    if (cb.status == MTLCommandBufferStatusError) {
                        NSLog(@"Nightjar VT444 presenter: %@", cb.error);
                        NJVt444Presenter *strongSelf = weakSelf;
                        if (strongSelf) {
                            atomic_store(&strongSelf->gpuError, true);
                        }
                    }
                }];
                s->inFlight[slot] = command;
                [command commit];
                s->next = (slot + 1) % NJ_RING;
                result = 0;
            } else {
                [command commit];
                [command waitUntilCompleted];
                if (command.status == MTLCommandBufferStatusError) {
                    NSLog(@"Nightjar VT444 presenter: %@", command.error);
                    atomic_store(&s->gpuError, true);
                    nj_vt444_evict(s);
                } else {
                    s->next = (slot + 1) % NJ_RING;
                    result = 0;
                }
            }
        }
        if (result == 0) {
            *out_slot_buffer = s->ring[slot];
        }
    cleanup:
        for (int i = 0; i < 2; i++) if (planes[i]) CFRelease(planes[i]);
        if (++s->frames >= 60) {
            s->frames = 0;
            CVMetalTextureCacheFlush(s.cache, 0);
        }
        return result;
    }
}

// Lightweight per-device CVMetalTextureCache for zero-copy GPU blits into SDL GPU's
// semi-planar 4:4:4 textures (`upload_vt444_gpu`), avoiding shader compilation and CPU
// readbacks on both SDR and HDR 10-bit 4:4:4 streams.
@interface NJVt444BlitCache : NSObject {
@public
    unsigned int frames;
    _Atomic bool gpuError;
}
@property id<MTLDevice> device;
@property CVMetalTextureCacheRef cache;
@end

@implementation NJVt444BlitCache
- (void)dealloc {
    if (_cache) {
        CFRelease(_cache);
        _cache = NULL;
    }
}
@end

static NSLock *nj_vt444_blit_lock = nil;

static NSMutableDictionary<NSNumber *, NJVt444BlitCache *> *nj_vt444_blit_caches(void) {
    static NSMutableDictionary<NSNumber *, NJVt444BlitCache *> *caches;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        caches = [NSMutableDictionary new];
        nj_vt444_blit_lock = [NSLock new];
    });
    return caches;
}

static void nj_vt444_blit_evict(NJVt444BlitCache *failed) {
    if (!failed || !failed.device) return;
    NSMutableDictionary<NSNumber *, NJVt444BlitCache *> *caches = nj_vt444_blit_caches();
    NSNumber *key = @(failed.device.registryID);
    [nj_vt444_blit_lock lock];
    if (caches[key] == failed) {
        [caches removeObjectForKey:key];
    }
    [nj_vt444_blit_lock unlock];
}

static NJVt444BlitCache *nj_vt444_blit_cache_for(id<MTLDevice> device) {
    if (!device) return nil;
    NSMutableDictionary<NSNumber *, NJVt444BlitCache *> *caches = nj_vt444_blit_caches();
    NSNumber *key = @(device.registryID);
    [nj_vt444_blit_lock lock];
    NJVt444BlitCache *ctx = caches[key];
    if (ctx && atomic_load(&ctx->gpuError)) {
        [caches removeObjectForKey:key];
        ctx = nil;
    }
    if (!ctx) {
        CVMetalTextureCacheRef cache = NULL;
        if (CVMetalTextureCacheCreate(NULL, NULL, device, NULL, &cache) == kCVReturnSuccess) {
            NJVt444BlitCache *made = [NJVt444BlitCache new];
            made.device = device;
            made.cache = cache;
            atomic_init(&made->gpuError, false);
            caches[key] = made;
            ctx = made;
        }
    }
    [nj_vt444_blit_lock unlock];
    return ctx;
}

typedef void *(*nj_vt444_texture_for_write_fn)(void *device, void *texture);

// Copies a native 4:4:4 biplanar CVPixelBuffer directly on the GPU into SDL GPU's cycled
// semi-planar MTLTextures on SDL's shared command queue (zero CPU lock or readback).
// Returns 0 on success, -2 when GPU blit is unavailable for these inputs (caller may fall
// back to `nj_vt444_lock_planes`), or -1 after a GPU execution error.
int nj_vt444_gpu_blit(
    void *gpu_device,
    void *command_queue,
    nj_vt444_texture_for_write_fn for_write,
    void *dst_plane0,
    void *dst_plane1,
    void *pixel_buffer
) {
    if (!gpu_device || !command_queue || !for_write || !dst_plane0 || !dst_plane1 || !pixel_buffer) {
        return -2;
    }
    @autoreleasepool {
        CVPixelBufferRef buffer = (CVPixelBufferRef)pixel_buffer;
        if (CVPixelBufferGetPlaneCount(buffer) != 2 || !CVPixelBufferGetIOSurface(buffer)) {
            return -2;
        }
        bool ten = false;
        switch (CVPixelBufferGetPixelFormatType(buffer)) {
            case 0x34343466u: // '444f'
            case 0x34343476u: // '444v'
                break;
            case 0x78663434u: // 'xf44'
            case 0x78343434u: // 'x444'
                ten = true;
                break;
            default:
                return -2;
        }
        size_t w0 = CVPixelBufferGetWidthOfPlane(buffer, 0);
        size_t h0 = CVPixelBufferGetHeightOfPlane(buffer, 0);
        size_t w1 = CVPixelBufferGetWidthOfPlane(buffer, 1);
        size_t h1 = CVPixelBufferGetHeightOfPlane(buffer, 1);
        if (w0 == 0 || h0 == 0 || w1 != w0 || h1 != h0) {
            return -2;
        }
        id<MTLCommandQueue> queue = (__bridge id<MTLCommandQueue>)command_queue;
        id<MTLDevice> device = queue.device;
        NJVt444BlitCache *s = nj_vt444_blit_cache_for(device);
        if (!s || !s.cache) {
            return -2;
        }
        if (atomic_load(&s->gpuError)) {
            nj_vt444_blit_evict(s);
            return -1;
        }
        CVMetalTextureRef planes[2] = {NULL, NULL};
        int result = -2;
        for (int i = 0; i < 2; i++) {
            MTLPixelFormat fmt = i ? (ten ? MTLPixelFormatRG16Unorm : MTLPixelFormatRG8Unorm)
                                   : (ten ? MTLPixelFormatR16Unorm : MTLPixelFormatR8Unorm);
            if (CVMetalTextureCacheCreateTextureFromImage(
                    NULL, s.cache, buffer, NULL, fmt, w0, h0, i, &planes[i]) != kCVReturnSuccess) {
                goto cleanup;
            }
        }
        {
            id<MTLTexture> src0 = CVMetalTextureGetTexture(planes[0]);
            id<MTLTexture> src1 = CVMetalTextureGetTexture(planes[1]);
            if (!src0 || !src1) {
                goto cleanup;
            }
            void *raw0 = for_write(gpu_device, dst_plane0);
            void *raw1 = for_write(gpu_device, dst_plane1);
            if (!raw0 || !raw1) {
                goto cleanup;
            }
            id<MTLTexture> dst0 = (__bridge id<MTLTexture>)raw0;
            id<MTLTexture> dst1 = (__bridge id<MTLTexture>)raw1;
            if (dst0.pixelFormat != src0.pixelFormat || dst1.pixelFormat != src1.pixelFormat
                || dst0.width != w0 || dst0.height != h0
                || dst1.width != w1 || dst1.height != h1) {
                goto cleanup;
            }
            id<MTLCommandBuffer> command = [queue commandBuffer];
            if (!command) {
                result = -1;
                goto cleanup;
            }
            id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
            if (!blit) {
                result = -1;
                goto cleanup;
            }
            MTLOrigin origin = MTLOriginMake(0, 0, 0);
            MTLSize size = MTLSizeMake(w0, h0, 1);
            [blit copyFromTexture:src0
                      sourceSlice:0
                      sourceLevel:0
                     sourceOrigin:origin
                       sourceSize:size
                        toTexture:dst0
                 destinationSlice:0
                 destinationLevel:0
                destinationOrigin:origin];
            [blit copyFromTexture:src1
                      sourceSlice:0
                      sourceLevel:0
                     sourceOrigin:origin
                       sourceSize:size
                        toTexture:dst1
                 destinationSlice:0
                 destinationLevel:0
                destinationOrigin:origin];
            [blit endEncoding];
            CFRetain(buffer);
            CVMetalTextureRef p0 = planes[0];
            CVMetalTextureRef p1 = planes[1];
            planes[0] = NULL;
            planes[1] = NULL;
            __weak NJVt444BlitCache *weakSelf = s;
            [command addCompletedHandler:^(id<MTLCommandBuffer> cb) {
                CFRelease(p0);
                CFRelease(p1);
                CFRelease(buffer);
                if (cb.status == MTLCommandBufferStatusError) {
                    NSLog(@"Nightjar VT444 GPU blit: %@", cb.error);
                    NJVt444BlitCache *strongSelf = weakSelf;
                    if (strongSelf) {
                        atomic_store(&strongSelf->gpuError, true);
                    }
                }
            }];
            [command commit];
            result = 0;
        }
    cleanup:
        for (int i = 0; i < 2; i++) {
            if (planes[i]) CFRelease(planes[i]);
        }
        if (++s->frames >= 60) {
            s->frames = 0;
            CVMetalTextureCacheFlush(s.cache, 0);
        }
        return result;
    }
}

// Read-only plane access for the `"gpu"` renderer's plane-shader presenter: locks the
// buffer and returns both plane bases and row bytes (plane 0 luma, plane 1 interleaved
// CbCr, both full size), balanced by `nj_vt444_unlock`. The presenter copies the rows
// synchronously into its transfer buffer while locked. Returns 0 on success, -1 when
// the buffer is not two-plane or cannot be locked.
int nj_vt444_lock_planes(void *pixel_buffer, void **plane0, void **plane1, int *row_bytes0, int *row_bytes1) {
    if (!pixel_buffer || !plane0 || !plane1 || !row_bytes0 || !row_bytes1) return -1;
    CVPixelBufferRef buffer = (CVPixelBufferRef)pixel_buffer;
    if (CVPixelBufferGetPlaneCount(buffer) != 2) return -1;
    if (CVPixelBufferLockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly) != kCVReturnSuccess) return -1;
    *plane0 = CVPixelBufferGetBaseAddressOfPlane(buffer, 0);
    *plane1 = CVPixelBufferGetBaseAddressOfPlane(buffer, 1);
    *row_bytes0 = (int)CVPixelBufferGetBytesPerRowOfPlane(buffer, 0);
    *row_bytes1 = (int)CVPixelBufferGetBytesPerRowOfPlane(buffer, 1);
    if (!*plane0 || !*plane1) {
        CVPixelBufferUnlockBaseAddress(buffer, kCVPixelBufferLock_ReadOnly);
        return -1;
    }
    return 0;
}

void nj_vt444_unlock(void *pixel_buffer) {
    if (pixel_buffer) {
        CVPixelBufferUnlockBaseAddress((CVPixelBufferRef)pixel_buffer, kCVPixelBufferLock_ReadOnly);
    }
}
