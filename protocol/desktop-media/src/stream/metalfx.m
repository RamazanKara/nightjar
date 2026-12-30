// MetalFX operates independently of SDL. Only IOSurfaces cross the boundary.
#import <TargetConditionals.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#if !TARGET_OS_SIMULATOR
#import <MetalFX/MetalFX.h>
#endif
#import <QuartzCore/CAMetalLayer.h>
#import <CoreVideo/CoreVideo.h>
#import <IOSurface/IOSurfaceRef.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

#if TARGET_OS_SIMULATOR
// MetalFX is unavailable on the iOS Simulator; expose no-op stubs so simulator builds link cleanly.
bool nj_metalfx_supported(void) { return false; }
void *nj_metalfx_new(void *layer, void *shared_queue, int iw, int ih, int ow, int oh) {
    (void)layer; (void)shared_queue; (void)iw; (void)ih; (void)ow; (void)oh;
    return NULL;
}
int nj_metalfx_draw(void *context, void *input, const float *parameters, double *gpu_ms) {
    (void)context; (void)input; (void)parameters; (void)gpu_ms;
    return -1;
}
void *nj_metalfx_slot_buffer(void *context, int slot) {
    (void)context; (void)slot;
    return NULL;
}
void nj_metalfx_free(void *context) { (void)context; }
#else

// Output images SDL draws. Rust pools one SDL_Texture per ring slot, so slots rotate round-robin
// without checking IOSurface use counts (pooled textures keep the IOSurface referenced). When SDL's
// shared MTLCommandQueue is provided, MetalFX submits asynchronously and relies on same-queue FIFO
// ordering with SDL's subsequent draw, retaining the input CVPixelBufferRef/textures until GPU
// completion; otherwise it falls back to a private queue with waitUntilCompleted.
#define NJ_RING 4

@interface NJSpatial : NSObject {
@public
    CVPixelBufferRef ring[NJ_RING];
    __strong id<MTLTexture> targets[NJ_RING];
    __strong id<MTLCommandBuffer> inFlight[NJ_RING];
    BOOL sharedQueue;
    int next;
    unsigned int frames;
    _Atomic uint64_t lastGpuMsBits;
    _Atomic bool gpuError;
}
@property id<MTLDevice> device;
@property id<MTLCommandQueue> queue;
@property id<MTLComputePipelineState> convert;
@property id<MTLFXSpatialScaler> scaler;
@property id<MTLTexture> rgb;
@property id<MTLTexture> scaled;
@property CVMetalTextureCacheRef cache;
@end
@implementation NJSpatial
- (void)dealloc {
    // `nj_metalfx_free` drains in-flight command buffers on the render thread before release;
    // never wait on command buffers in `dealloc` because ARC may run it on Metal's serial
    // completion queue.
    for (int i = 0; i < NJ_RING; i++) {
        inFlight[i] = nil;
    }
    if (_cache) CFRelease(_cache);
    for (int i = 0; i < NJ_RING; i++) if (ring[i]) CFRelease(ring[i]);
}
@end

static inline void nj_metalfx_store_gpu_ms(NJSpatial *s, double ms) {
    uint64_t bits = 0;
    memcpy(&bits, &ms, sizeof(bits));
    atomic_store_explicit(&s->lastGpuMsBits, bits, memory_order_relaxed);
}

static inline double nj_metalfx_load_gpu_ms(NJSpatial *s) {
    uint64_t bits = atomic_load_explicit(&s->lastGpuMsBits, memory_order_relaxed);
    double ms = 0.0;
    memcpy(&ms, &bits, sizeof(ms));
    return ms;
}

static MTLSize nj_metalfx_threadgroup_size(id<MTLComputePipelineState> pipeline) {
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

// A BGRA IOSurface image the scaler writes and SDL's Metal renderer reads.
static bool nj_new_output(NJSpatial *s, CVPixelBufferRef *buffer, id<MTLTexture> __strong *texture) {
    CVPixelBufferRef b=NULL;
    NSDictionary *attributes=@{(id)kCVPixelBufferIOSurfacePropertiesKey:@{},(id)kCVPixelBufferMetalCompatibilityKey:@YES};
    if (CVPixelBufferCreate(NULL,s.scaler.outputWidth,s.scaler.outputHeight,kCVPixelFormatType_32BGRA,(__bridge CFDictionaryRef)attributes,&b)!=kCVReturnSuccess) return false;
    MTLTextureDescriptor *d=[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:MTLPixelFormatBGRA8Unorm width:s.scaler.outputWidth height:s.scaler.outputHeight mipmapped:NO];
    d.usage=MTLTextureUsageShaderRead;
    id<MTLTexture> t=[s.device newTextureWithDescriptor:d iosurface:CVPixelBufferGetIOSurface(b) plane:0];
    if (!t) { CFRelease(b); return false; }
    *buffer=b; *texture=t;
    return true;
}

bool nj_metalfx_supported(void) {
    static bool cached = false;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        @autoreleasepool {
            id<MTLDevice> device=MTLCreateSystemDefaultDevice();
            cached = device && [MTLFXSpatialScalerDescriptor supportsDevice:device];
        }
    });
    return cached;
}

// The conversion kernel is the same for every size and scaler, so it is compiled once per device:
// a window resize builds a new scaler, and newLibraryWithSource there compiled it again on the
// presenting thread.
static id<MTLComputePipelineState> nj_conversion_pipeline(id<MTLDevice> device) {
    static NSMutableDictionary<NSNumber *, id<MTLComputePipelineState>> *pipelines;
    static NSLock *lock;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        pipelines=[NSMutableDictionary new];
        lock=[NSLock new];
    });
    NSNumber *key=@(device.registryID);
    [lock lock];
    id<MTLComputePipelineState> pipeline=pipelines[key];
    [lock unlock];
    if (pipeline) return pipeline;
    // Inputs are normalized NV12/P010. Full-res luma is read directly at integer pixel
    // coordinates (`access::read`), keeping bilinear sampling only for half-res chroma `uv`.
    NSString *source = @"#include <metal_stdlib>\nusing namespace metal;\n"
    "kernel void yuv(texture2d<float, access::read> y [[texture(0)]], texture2d<float, access::sample> uv [[texture(1)]], texture2d<float, access::write> rgb [[texture(2)]], constant float4 *p [[buffer(0)]], uint2 xy [[thread_position_in_grid]]) {"
    "if (xy.x >= rgb.get_width() || xy.y >= rgb.get_height() || xy.x >= y.get_width() || xy.y >= y.get_height()) return;"
    "constexpr sampler sm(coord::normalized, address::clamp_to_edge, filter::linear);"
    // Half-resolution UV may extend into decoder padding. Clamp to the last visible sample.
    "float2 last=ceil(0.5f*float2(rgb.get_width(),rgb.get_height()))-0.5f;"
    "float2 pos=min((float2(xy)+p[2].xy)*0.5f,last)/float2(uv.get_width(),uv.get_height());"
    "float l=(y.read(xy).r-p[0].x)*p[0].y; float2 c=(uv.sample(sm,pos).rg-p[0].z)*p[0].w;"
    "rgb.write(float4(saturate(float3(l+p[1].x*c.y,l+p[1].y*c.x+p[1].z*c.y,l+p[1].w*c.x)),1.0f),xy);}";
    NSError *error = nil;
    id<MTLLibrary> library = [device newLibraryWithSource:source options:nil error:&error];
    if (!library) { NSLog(@"Nightjar MetalFX conversion: %@", error); return nil; }
    pipeline = [device newComputePipelineStateWithFunction:[library newFunctionWithName:@"yuv"] error:&error];
    if (!pipeline) { NSLog(@"Nightjar MetalFX conversion: %@", error); return nil; }
    [lock lock];
    // Another stream may have built it meanwhile; keep one pipeline per device.
    if (pipelines[key]) pipeline=pipelines[key]; else pipelines[key]=pipeline;
    [lock unlock];
    return pipeline;
}

void *nj_metalfx_new(void *layer, void *shared_queue, int iw, int ih, int ow, int oh) {
    @autoreleasepool {
        if (!layer || iw <= 0 || ih <= 0 || ow < iw || oh < ih) return NULL;
        NJSpatial *s = [NJSpatial new];
        s.device = ((__bridge CAMetalLayer *)layer).device;
        if (!s.device || ![MTLFXSpatialScalerDescriptor supportsDevice:s.device]) return NULL;
        atomic_init(&s->lastGpuMsBits, 0);
        atomic_init(&s->gpuError, false);
        if (shared_queue) {
            s.queue = (__bridge id<MTLCommandQueue>)shared_queue;
            s->sharedQueue = YES;
        } else {
            s.queue = [s.device newCommandQueue];
            s->sharedQueue = NO;
        }
        s.convert = nj_conversion_pipeline(s.device);
        MTLFXSpatialScalerDescriptor *d = [MTLFXSpatialScalerDescriptor new];
        d.inputWidth=iw; d.inputHeight=ih; d.outputWidth=ow; d.outputHeight=oh;
        d.colorTextureFormat=MTLPixelFormatBGRA8Unorm;
        d.outputTextureFormat=MTLPixelFormatBGRA8Unorm;
        d.colorProcessingMode=MTLFXSpatialScalerColorProcessingModePerceptual;
        s.scaler=[d newSpatialScalerWithDevice:s.device];
        if (!s.scaler || !s.convert || !s.queue) return NULL;
        MTLTextureDescriptor *t=[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:d.colorTextureFormat width:iw height:ih mipmapped:NO];
        t.storageMode=MTLStorageModePrivate;
        t.usage=s.scaler.colorTextureUsage|MTLTextureUsageShaderWrite;
        s.rgb=[s.device newTextureWithDescriptor:t];
        // MetalFX writes only private textures; a blit copies the result into an IOSurface image.
        t.width=ow; t.height=oh; t.usage=s.scaler.outputTextureUsage;
        s.scaled=[s.device newTextureWithDescriptor:t];
        CVMetalTextureCacheRef cache=NULL;
        if (CVMetalTextureCacheCreate(NULL,NULL,s.device,NULL,&cache)!=kCVReturnSuccess) return NULL;
        s.cache=cache;
        if (!s.rgb || !s.scaled) return NULL;
        return (__bridge_retained void *)s;
    }
}

// The progressive picture uses the top-field attachment. Keep the stream's
// horizontal siting (left by default) if the decoder provides no location.
static void nj_chroma_offsets(CVPixelBufferRef buffer, float *offset) {
    CFTypeRef location = CVBufferCopyAttachment(buffer, kCVImageBufferChromaLocationTopFieldKey, NULL);
    if (!location) return;
    if (CFEqual(location, kCVImageBufferChromaLocation_Left) ||
        CFEqual(location, kCVImageBufferChromaLocation_TopLeft) ||
        CFEqual(location, kCVImageBufferChromaLocation_BottomLeft)) {
        offset[0] = 1.0f;
    } else if (CFEqual(location, kCVImageBufferChromaLocation_Center) ||
               CFEqual(location, kCVImageBufferChromaLocation_Top) ||
               CFEqual(location, kCVImageBufferChromaLocation_Bottom)) {
        offset[0] = 0.5f;
    }
    if (CFEqual(location, kCVImageBufferChromaLocation_TopLeft) ||
        CFEqual(location, kCVImageBufferChromaLocation_Top)) {
        offset[1] = 1.0f;
    } else if (CFEqual(location, kCVImageBufferChromaLocation_BottomLeft) ||
               CFEqual(location, kCVImageBufferChromaLocation_Bottom)) {
        offset[1] = 0.0f;
    }
    CFRelease(location);
}

// Writes into the next ring slot and returns its index (0..NJ_RING-1), or -1 on failure. There is
// no CPU pixel readback; the wait keeps SDL's queue from reading the image before it is written.
int nj_metalfx_draw(void *context, void *input, const float *parameters, double *gpu_ms) {
    if (!context || !parameters) return -1;
    @autoreleasepool {
        NJSpatial *s = (__bridge NJSpatial *)context;
        if (atomic_load(&s->gpuError)) return -1;
        CVPixelBufferRef buffer = input;
        if (!buffer || CVPixelBufferGetPlaneCount(buffer) != 2) return -1;
        OSType format = CVPixelBufferGetPixelFormatType(buffer);
        bool ten = format == kCVPixelFormatType_420YpCbCr10BiPlanarVideoRange
            || format == kCVPixelFormatType_420YpCbCr10BiPlanarFullRange;
        if (!ten && format != kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange
            && format != kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) return -1;
        CVMetalTextureRef planes[2] = {NULL, NULL};
        int slot = s->next;
        int result = -1;
        if (s->inFlight[slot]) {
            [s->inFlight[slot] waitUntilCompleted];
            s->inFlight[slot] = nil;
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
        if (!s->ring[slot] && !nj_new_output(s, &s->ring[slot], &s->targets[slot])) {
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
            [e setTexture:s.rgb atIndex:2];
            float params[12] = {0};
            memcpy(params, parameters, 10 * sizeof(float));
            nj_chroma_offsets(buffer, &params[8]);
            [e setBytes:params length:sizeof(params) atIndex:0];
            [e dispatchThreads:MTLSizeMake(s.rgb.width, s.rgb.height, 1)
         threadsPerThreadgroup:nj_metalfx_threadgroup_size(s.convert)];
            [e endEncoding];
            s.scaler.colorTexture = s.rgb;
            s.scaler.outputTexture = s.scaled;
            s.scaler.inputContentWidth = s.rgb.width;
            s.scaler.inputContentHeight = s.rgb.height;
            [s.scaler encodeToCommandBuffer:command];
            id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
            if (!blit) {
                goto cleanup;
            }
            [blit copyFromTexture:s.scaled toTexture:s->targets[slot]];
            [blit endEncoding];
            if (s->sharedQueue) {
                CFRetain(buffer);
                CVMetalTextureRef p0 = planes[0];
                CVMetalTextureRef p1 = planes[1];
                planes[0] = NULL;
                planes[1] = NULL;
                __weak NJSpatial *weakSelf = s;
                [command addCompletedHandler:^(id<MTLCommandBuffer> cb) {
                    CFRelease(p0);
                    CFRelease(p1);
                    CFRelease(buffer);
                    NJSpatial *strongSelf = weakSelf;
                    if (cb.status == MTLCommandBufferStatusError) {
                        NSLog(@"Nightjar MetalFX: %@", cb.error);
                        if (strongSelf) {
                            atomic_store(&strongSelf->gpuError, true);
                        }
                    } else if (strongSelf) {
                        double ms = (cb.GPUEndTime - cb.GPUStartTime) * 1000.0;
                        nj_metalfx_store_gpu_ms(strongSelf, ms);
                    }
                }];
                s->inFlight[slot] = command;
                [command commit];
                s->next = (slot + 1) % NJ_RING;
                result = slot;
                if (gpu_ms) {
                    *gpu_ms = nj_metalfx_load_gpu_ms(s);
                }
            } else {
                [command commit];
                [command waitUntilCompleted];
                if (command.status == MTLCommandBufferStatusError) {
                    NSLog(@"Nightjar MetalFX: %@", command.error);
                } else {
                    s->next = (slot + 1) % NJ_RING;
                    result = slot;
                }
                double ms = (command.GPUEndTime - command.GPUStartTime) * 1000.0;
                nj_metalfx_store_gpu_ms(s, ms);
                if (gpu_ms) *gpu_ms = ms;
            }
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

void *nj_metalfx_slot_buffer(void *context, int slot) {
    if (!context || slot < 0 || slot >= NJ_RING) return NULL;
    NJSpatial *s = (__bridge NJSpatial *)context;
    return s->ring[slot];
}

void nj_metalfx_free(void *context) {
    @autoreleasepool {
        if (context) {
            NJSpatial *s = (__bridge NJSpatial *)context;
            for (int i = 0; i < NJ_RING; i++) {
                if (s->inFlight[i]) {
                    [s->inFlight[i] waitUntilCompleted];
                    s->inFlight[i] = nil;
                }
            }
        }
        (void)CFBridgingRelease(context);
    }
}

#endif // !TARGET_OS_SIMULATOR
