// The Qualcomm search for frame generation: see qcom_motion.h.

#include "qcom_motion.h"

#include <EGL/egl.h>
#include <EGL/eglext.h>
#include <GLES3/gl3.h>
// After gl3.h, whose types it uses
#include <GLES2/gl2ext.h>
#include <android/log.h>
#include <dlfcn.h>
#include <poll.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <condition_variable>
#include <cstring>
#include <limits>
#include <mutex>
#include <thread>
#include <unordered_map>

#define FG_LOG(level, ...) __android_log_print(ANDROID_LOG_##level, "FrameGenQcom", __VA_ARGS__)

namespace framegen {
namespace {

// GL_QCOM_motion_estimation
constexpr GLenum kSearchBlockX = 0x8C90;
constexpr GLenum kSearchBlockY = 0x8C91;
using EstimateMotion = void (*)(GLuint ref, GLuint target, GLuint output);

// The driver's block the half-size search is made for: it is the contract's 16x16 at full size
constexpr int kBlock = 8;
// The newest finished, two a renderer's last draws read, two it keeps for its last pictures, one
// being written and one to spare
constexpr size_t kAnswers = 7;
// More than a decoder's buffers; the oldest goes when a decoder change brings new ones
constexpr size_t kMaxImages = 24;
constexpr EGLTimeKHR kGpuTimeoutNs = 500'000'000;
constexpr int kEmptyRounds = 8;
// More than this is a GPU busy with something else, not the way there and back
constexpr int64_t kMostEmptyNs = 300'000;

int64_t nowNs() {
    timespec t {};
    clock_gettime(CLOCK_MONOTONIC, &t);
    return int64_t(t.tv_sec) * 1'000'000'000 + t.tv_nsec;
}

bool waitFence(int fd, int64_t timeoutNs) {
    const int64_t deadline = nowNs() + std::max<int64_t>(0, timeoutNs);
    for (;;) {
        const int64_t remainingNs = deadline - nowNs();
        const int timeoutMs = remainingNs <= 0
                ? 0
                : static_cast<int>(std::min<int64_t>(
                        (remainingNs + 999'999) / 1'000'000,
                        std::numeric_limits<int>::max()));
        pollfd fence {fd, POLLIN, 0};
        const int ready = poll(&fence, 1, timeoutMs);
        if (ready < 0) {
            if (errno == EINTR && remainingNs > 0) continue;
            return false;
        }
        if (ready == 0) return false;
        return (fence.revents & POLLIN) != 0;
    }
}

bool hasWord(const char* list, const char* word) {
    const size_t length = strlen(word);
    for (const char* at = list; at && (at = strstr(at, word)); at += length) {
        if ((at == list || at[-1] == ' ') && (at[length] == ' ' || at[length] == 0)) return true;
    }
    return false;
}

const char* const kVertex = R"(#version 300 es
out highp vec2 uv;
void main() {
    vec2 corner = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));
    uv = corner;
    gl_Position = vec4(corner * 2.0 - 1.0, 0.0, 1.0);
}
)";

// Rows from the top in the buffer are rows from the bottom in the texture drawn into, so the
// picture keeps its order in memory. Each sample lies between four pixels and averages them.
const char* const kLumaRaw = R"(#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
#extension GL_EXT_YUV_target : require
precision highp float;
uniform __samplerExternal2DY2YEXT source;
float luma(vec2 at) { return texture(source, at).r; }
)";
const char* const kLumaFromColour = R"(#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES source;
float luma(vec2 at) { return dot(texture(source, at).rgb, vec3(0.2126, 0.7152, 0.0722)); }
)";
const char* const kLumaDrawn = R"(#version 300 es
#extension GL_OES_EGL_image_external_essl3 : require
precision highp float;
uniform samplerExternalOES source;
float luma(vec2 at) { return texture(source, at).r; }
)";
const char* const kLumaMain = R"(
uniform vec4 picture; // the stream's picture in the buffer: corner, size
uniform vec4 step_;   // xy: between samples, z: samples along an edge
in vec2 uv;
out vec4 color;
void main() {
    vec2 middle = picture.xy + uv * picture.zw;
    int count = int(step_.z);
    float sum = 0.0;
    for (int y = 0; y < count; ++y)
        for (int x = 0; x < count; ++x)
            sum += luma(middle + (vec2(float(x), float(y)) - 0.5 * float(count - 1)) * step_.xy);
    color = vec4(sum / float(count * count), 0.0, 0.0, 1.0);
}
)";

GLuint compile(GLenum type, const char* first, const char* second) {
    const GLuint shader = glCreateShader(type);
    const char* parts[] = {first, second};
    glShaderSource(shader, second ? 2 : 1, parts, nullptr);
    glCompileShader(shader);
    GLint ok = 0;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &ok);
    if (ok) return shader;
    char log[512] = {};
    glGetShaderInfoLog(shader, sizeof(log), nullptr, log);
    FG_LOG(WARN, "shader: %s", log);
    glDeleteShader(shader);
    return 0;
}

struct Buffers {
    int (*allocate)(const AHardwareBuffer_Desc*, AHardwareBuffer**) = nullptr;
    void (*acquire)(AHardwareBuffer*) = nullptr;
    void (*release)(AHardwareBuffer*) = nullptr;
    void (*describe)(const AHardwareBuffer*, AHardwareBuffer_Desc*) = nullptr;

    // From Android 8 on, so looked up rather than linked
    bool load() {
        void* library = dlopen("libnativewindow.so", RTLD_NOW | RTLD_LOCAL);
        if (!library) return false;
        allocate = reinterpret_cast<decltype(allocate)>(dlsym(library, "AHardwareBuffer_allocate"));
        acquire = reinterpret_cast<decltype(acquire)>(dlsym(library, "AHardwareBuffer_acquire"));
        release = reinterpret_cast<decltype(release)>(dlsym(library, "AHardwareBuffer_release"));
        describe = reinterpret_cast<decltype(describe)>(dlsym(library, "AHardwareBuffer_describe"));
        return allocate && acquire && release && describe;
    }
};

}  // namespace

struct QcomMotion::State {
    // One answer's buffer. `held` counts who still reads it: the shared pointers given out.
    struct Answer {
        AHardwareBuffer* buffer = nullptr;
        EGLImageKHR image = EGL_NO_IMAGE_KHR;
        GLuint texture = 0;
        std::shared_ptr<int> held = std::make_shared<int>(0);
    };
    struct Imported {
        EGLImageKHR image = EGL_NO_IMAGE_KHR;
        GLuint texture = 0;
        uint32_t width = 0, height = 0;
        uint64_t used = 0;
    };

    Buffers buffers;
    PictureKind kind = PictureKind::Decoded;
    uint32_t width = 0, height = 0;    // of the luma searched: half the searched size, whole blocks
    uint32_t innerWidth = 0, innerHeight = 0;  // the part of it the picture fills
    uint32_t columns = 0, rows = 0;

    EGLDisplay display = EGL_NO_DISPLAY;
    EGLContext context = EGL_NO_CONTEXT;
    EGLSurface surface = EGL_NO_SURFACE;
    PFNEGLGETNATIVECLIENTBUFFERANDROIDPROC clientBuffer = nullptr;
    PFNEGLCREATEIMAGEKHRPROC createImage = nullptr;
    PFNEGLDESTROYIMAGEKHRPROC destroyImage = nullptr;
    PFNEGLCREATESYNCKHRPROC createSync = nullptr;
    PFNEGLDESTROYSYNCKHRPROC destroySync = nullptr;
    PFNEGLCLIENTWAITSYNCKHRPROC waitSync = nullptr;
    PFNGLEGLIMAGETARGETTEXTURE2DOESPROC imageTexture = nullptr;
    EstimateMotion estimate = nullptr;

    GLuint program = 0, framebuffer = 0;
    GLint pictureAt = -1, stepAt = -1;
    GLuint luma[2] = {};
    int64_t emptyNs = 0;  // what a wait for the GPU takes with nothing to do
    int newest = 0;
    bool havePrevious = false;
    int64_t previousId = 0;
    std::array<Answer, kAnswers> answers;
    std::unordered_map<AHardwareBuffer*, Imported> images;
    uint64_t turn = 0;

    std::thread thread;
    std::mutex mutex;
    std::condition_variable wake;
    bool quit = false, ready = false, restart = false, waiting = false, finished = false;
    int64_t completedId = 0;
    std::string error;
    SearchPicture next;
    SearchAnswer done;

    bool fail(const char* what) {
        std::lock_guard<std::mutex> lock(mutex);
        char text[160];
        snprintf(text, sizeof(text), "%s (GL 0x%x, EGL 0x%x)", what, glGetError(), eglGetError());
        error = text;
        return false;
    }

    bool setUp();
    bool setUpContext();
    bool setUpProgram();
    bool setUpTextures();
    bool clear(GLuint texture);
    Imported* import(AHardwareBuffer* buffer);
    void drop(AHardwareBuffer* buffer, Imported& imported);
    bool drawLuma(const SearchPicture& picture);
    bool finishGpu();
    bool measureEmpty();
    bool search(const SearchPicture& picture);
    void run();
    void tearDown();
};

bool QcomMotion::State::setUpContext() {
    display = eglGetDisplay(EGL_DEFAULT_DISPLAY);
    if (display == EGL_NO_DISPLAY || !eglInitialize(display, nullptr, nullptr)) return fail("no EGL display");
    const char* extensions = eglQueryString(display, EGL_EXTENSIONS);
    for (const char* needed : {"EGL_ANDROID_image_native_buffer", "EGL_ANDROID_get_native_client_buffer",
                               "EGL_KHR_fence_sync"}) {
        if (!hasWord(extensions, needed)) return fail(needed);
    }
    const EGLint wanted[] = {EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT_KHR, EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_NONE};
    EGLConfig config = nullptr;
    EGLint count = 0;
    if (!eglChooseConfig(display, wanted, &config, 1, &count) || count == 0) return fail("no EGL config");
    // Below high-priority renderers so a real picture's draw still comes first, without starving
    // the search behind async decode. Fall back to a plain context if the extension is absent or rejected.
    const EGLint plainAttributes[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
    if (hasWord(extensions, "EGL_IMG_context_priority")) {
        const EGLint mediumAttributes[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_CONTEXT_PRIORITY_LEVEL_IMG,
                                           EGL_CONTEXT_PRIORITY_MEDIUM_IMG, EGL_NONE};
        context = eglCreateContext(display, config, EGL_NO_CONTEXT, mediumAttributes);
        if (context == EGL_NO_CONTEXT) eglGetError();
    }
    if (context == EGL_NO_CONTEXT) {
        context = eglCreateContext(display, config, EGL_NO_CONTEXT, plainAttributes);
    }
    const EGLint tiny[] = {EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE};
    surface = eglCreatePbufferSurface(display, config, tiny);
    if (context == EGL_NO_CONTEXT || surface == EGL_NO_SURFACE || !eglMakeCurrent(display, surface, surface, context)) {
        return fail("no OpenGL ES 3 context");
    }
#define FG_LOAD(to, name) to = reinterpret_cast<decltype(to)>(eglGetProcAddress(name))
    FG_LOAD(clientBuffer, "eglGetNativeClientBufferANDROID");
    FG_LOAD(createImage, "eglCreateImageKHR");
    FG_LOAD(destroyImage, "eglDestroyImageKHR");
    FG_LOAD(createSync, "eglCreateSyncKHR");
    FG_LOAD(destroySync, "eglDestroySyncKHR");
    FG_LOAD(waitSync, "eglClientWaitSyncKHR");
    FG_LOAD(imageTexture, "glEGLImageTargetTexture2DOES");
    FG_LOAD(estimate, "glTexEstimateMotionQCOM");
#undef FG_LOAD
    const char* gl = reinterpret_cast<const char*>(glGetString(GL_EXTENSIONS));
    if (!hasWord(gl, "GL_QCOM_motion_estimation") || !estimate) return fail("no GL_QCOM_motion_estimation");
    if (!hasWord(gl, "GL_OES_EGL_image_external_essl3") || !clientBuffer || !createImage || !destroyImage ||
            !createSync || !destroySync || !waitSync || !imageTexture) {
        return fail("the driver lacks shared images");
    }
    GLint blockX = 0, blockY = 0;
    glGetIntegerv(kSearchBlockX, &blockX);
    glGetIntegerv(kSearchBlockY, &blockY);
    if (blockX != kBlock || blockY != kBlock) return fail("the driver's blocks are not 8x8");
    return true;
}

bool QcomMotion::State::setUpProgram() {
    const char* gl = reinterpret_cast<const char*>(glGetString(GL_EXTENSIONS));
    const GLuint vertex = compile(GL_VERTEX_SHADER, kVertex, nullptr);
    const bool drawn = kind == PictureKind::Luma;
    GLuint fragment = !drawn && hasWord(gl, "GL_EXT_YUV_target") ? compile(GL_FRAGMENT_SHADER, kLumaRaw, kLumaMain) : 0;
    if (!fragment) fragment = compile(GL_FRAGMENT_SHADER, drawn ? kLumaDrawn : kLumaFromColour, kLumaMain);
    if (!vertex || !fragment) return fail("the luma shader does not compile");
    program = glCreateProgram();
    glAttachShader(program, vertex);
    glAttachShader(program, fragment);
    glLinkProgram(program);
    glDeleteShader(vertex);
    glDeleteShader(fragment);
    GLint linked = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &linked);
    if (!linked) return fail("the luma shader does not link");
    glUseProgram(program);
    glUniform1i(glGetUniformLocation(program, "source"), 0);
    pictureAt = glGetUniformLocation(program, "picture");
    stepAt = glGetUniformLocation(program, "step_");
    return true;
}

// Bound to the framebuffer, which stays bound
bool QcomMotion::State::clear(GLuint texture) {
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, texture, 0);
    if (glCheckFramebufferStatus(GL_FRAMEBUFFER) != GL_FRAMEBUFFER_COMPLETE) return false;
    const GLfloat zero[4] = {};
    glClearBufferfv(GL_COLOR, 0, zero);
    return true;
}

bool QcomMotion::State::setUpTextures() {
    glGenFramebuffers(1, &framebuffer);
    glBindFramebuffer(GL_FRAMEBUFFER, framebuffer);
    glGenTextures(2, luma);
    for (const GLuint texture : luma) {
        glBindTexture(GL_TEXTURE_2D, texture);
        glTexStorage2D(GL_TEXTURE_2D, 1, GL_R8, GLsizei(width), GLsizei(height));
        if (!clear(texture)) return fail("no luma texture");
    }
    AHardwareBuffer_Desc desc {};
    desc.width = columns;
    desc.height = rows;
    desc.layers = 1;
    desc.format = AHARDWAREBUFFER_FORMAT_R16G16B16A16_FLOAT;
    desc.usage = AHARDWAREBUFFER_USAGE_GPU_SAMPLED_IMAGE | AHARDWAREBUFFER_USAGE_GPU_COLOR_OUTPUT;
#ifdef FRAME_GEN_DEVICE_TEST
    desc.usage |= AHARDWAREBUFFER_USAGE_CPU_READ_OFTEN;
#endif
    for (Answer& answer : answers) {
        if (buffers.allocate(&desc, &answer.buffer) != 0) return fail("no buffer for the vectors");
        const EGLint kept[] = {EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE};
        answer.image = createImage(display, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID, clientBuffer(answer.buffer), kept);
        if (answer.image == EGL_NO_IMAGE_KHR) return fail("no image for the vectors");
        glGenTextures(1, &answer.texture);
        glBindTexture(GL_TEXTURE_2D, answer.texture);
        imageTexture(GL_TEXTURE_2D, answer.image);
        if (!clear(answer.texture)) return fail("the vectors' image cannot be drawn into");
    }
    return glGetError() == GL_NO_ERROR || fail("setting up the textures");
}

bool QcomMotion::State::setUp() {
    return (buffers.load() || fail("no hardware buffers")) && setUpContext() && setUpProgram() && setUpTextures() &&
            measureEmpty();
}

void QcomMotion::State::drop(AHardwareBuffer* buffer, Imported& imported) {
    if (imported.texture) glDeleteTextures(1, &imported.texture);
    if (imported.image != EGL_NO_IMAGE_KHR) destroyImage(display, imported.image);
    buffers.release(buffer);
}

QcomMotion::State::Imported* QcomMotion::State::import(AHardwareBuffer* buffer) {
    auto it = images.find(buffer);
    if (it == images.end()) {
        if (images.size() >= kMaxImages) {
            auto oldest = std::min_element(images.begin(), images.end(),
                    [](const auto& a, const auto& b) { return a.second.used < b.second.used; });
            drop(oldest->first, oldest->second);
            images.erase(oldest);
        }
        Imported imported;
        const EGLint kept[] = {EGL_IMAGE_PRESERVED_KHR, EGL_TRUE, EGL_NONE};
        imported.image = createImage(display, EGL_NO_CONTEXT, EGL_NATIVE_BUFFER_ANDROID, clientBuffer(buffer), kept);
        if (imported.image == EGL_NO_IMAGE_KHR) return nullptr;
        AHardwareBuffer_Desc desc {};
        buffers.describe(buffer, &desc);
        imported.width = desc.width;
        imported.height = desc.height;
        glGenTextures(1, &imported.texture);
        glBindTexture(GL_TEXTURE_EXTERNAL_OES, imported.texture);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
        glTexParameteri(GL_TEXTURE_EXTERNAL_OES, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
        imageTexture(GL_TEXTURE_EXTERNAL_OES, imported.image);
        // Held, so no other buffer comes to this address while it is known here
        buffers.acquire(buffer);
        it = images.emplace(buffer, imported).first;
    }
    it->second.used = ++turn;
    return &it->second;
}

bool QcomMotion::State::drawLuma(const SearchPicture& picture) {
    Imported* imported = import(picture.buffer);
    if (!imported) return fail("a decoded picture cannot be shared");
    // How many pixels of the picture one of the small one's covers; each sample averages two
    const float covers = picture.width * float(imported->width) / float(innerWidth);
    const int samples = std::clamp(int(covers / 2.0f + 0.5f), 1, 4);
    glFramebufferTexture2D(GL_FRAMEBUFFER, GL_COLOR_ATTACHMENT0, GL_TEXTURE_2D, luma[newest], 0);
    glUseProgram(program);
    glActiveTexture(GL_TEXTURE0);
    glBindTexture(GL_TEXTURE_EXTERNAL_OES, imported->texture);
    // Whole blocks reach a little past the picture: the texture's edge fills what is over
    glUniform4f(pictureAt, picture.left, picture.top, picture.width * float(width) / float(innerWidth),
                picture.height * float(height) / float(innerHeight));
    glUniform4f(stepAt, picture.width / float(innerWidth) / float(samples),
                picture.height / float(innerHeight) / float(samples), float(samples), 0.0f);
    glViewport(0, 0, GLsizei(width), GLsizei(height));
    glDrawArrays(GL_TRIANGLES, 0, 3);
    return true;
}

bool QcomMotion::State::finishGpu() {
    const EGLSyncKHR sync = createSync(display, EGL_SYNC_FENCE_KHR, nullptr);
    if (sync == EGL_NO_SYNC_KHR) return fail("no fence");
    const EGLint result = waitSync(display, sync, EGL_SYNC_FLUSH_COMMANDS_BIT_KHR, kGpuTimeoutNs);
    destroySync(display, sync);
    return result == EGL_CONDITION_SATISFIED_KHR || fail("the GPU did not finish a search");
}

// A part of the wait for a search is the way through the driver and back, during which the GPU
// is free. The GPU's own timers are no help: they miss some of the driver's search, or all of
// it. So the shortest of a few waits for a single pixel is taken off. What is left was still
// more than the kernel's count of the GPU's busy time.
bool QcomMotion::State::measureEmpty() {
    glEnable(GL_SCISSOR_TEST);
    glScissor(0, 0, 1, 1);
    for (int i = 0; i < kEmptyRounds; ++i) {
        const int64_t start = nowNs();
        if (!clear(luma[0]) || !finishGpu()) return false;
        const int64_t took = nowNs() - start;
        emptyNs = i == 0 ? took : std::min(emptyNs, took);
    }
    glDisable(GL_SCISSOR_TEST);
    emptyNs = std::min(emptyNs, kMostEmptyNs);
    return true;
}

bool QcomMotion::State::search(const SearchPicture& picture) {
    if (picture.fence >= 0) {
        // Written by now or in a moment: the renderer drew it already
        if (!waitFence(picture.fence, static_cast<int64_t>(kGpuTimeoutNs))) {
            return fail("the decoder did not finish a picture");
        }
    }
    if (picture.written && !picture.written()) return fail("the renderer did not finish a picture");
    const int64_t start = nowNs();
    newest ^= 1;
    if (!drawLuma(picture)) return false;
    Answer* free = nullptr;
    if (havePrevious) {
        for (Answer& answer : answers) {
            if (answer.held.use_count() == 1) free = &answer;
        }
    }
    if (free) estimate(luma[newest], luma[newest ^ 1], free->texture);
    if (!finishGpu()) return false;
    const GLenum problem = glGetError();
    if (problem != GL_NO_ERROR) return fail("the driver refused a search");
    if (free) {
        SearchAnswer answer;
        answer.buffer = free->buffer;
        answer.columns = columns;
        answer.rows = rows;
        answer.previousId = previousId;
        answer.newestId = picture.id;
        answer.tookNs = std::max(nowNs() - start - emptyNs, int64_t(0));
        answer.keep = free->held;
        std::lock_guard<std::mutex> lock(mutex);
        done = std::move(answer);
    }
    havePrevious = true;
    previousId = picture.id;
    return true;
}

void QcomMotion::State::run() {
    // Beside the picture, never before it
    setpriority(PRIO_PROCESS, 0, -4);
    const bool works = setUp();
    std::unique_lock<std::mutex> lock(mutex);
    ready = true;
    wake.notify_all();
    while (works && error.empty()) {
        wake.wait(lock, [this] { return quit || waiting; });
        if (quit) break;
        SearchPicture picture = std::move(next);
        next = {};
        waiting = false;
        if (restart) havePrevious = false;
        restart = false;
        const int64_t pictureId = picture.id;
        lock.unlock();
        search(picture);
        if (picture.fence >= 0) close(picture.fence);
        picture = {};  // back to the decoder before waiting for the next
        lock.lock();
        completedId = pictureId;
        wake.notify_all();
    }
    if (next.fence >= 0) close(next.fence);
    next = {};
    done = {};
    finished = true;
    wake.notify_all();
    lock.unlock();
    tearDown();
}

void QcomMotion::State::tearDown() {
    if (display == EGL_NO_DISPLAY) return;
    if (context != EGL_NO_CONTEXT) {
        for (auto& [buffer, imported] : images) drop(buffer, imported);
        images.clear();
        for (Answer& answer : answers) {
            if (answer.texture) glDeleteTextures(1, &answer.texture);
            if (answer.image != EGL_NO_IMAGE_KHR) destroyImage(display, answer.image);
        }
    }
    // What a renderer still reads, it has imported and holds itself
    for (Answer& answer : answers) {
        if (answer.buffer) buffers.release(answer.buffer);
        answer.buffer = nullptr;
    }
    // Not eglTerminate(): the app's own drawing shares the display
    eglMakeCurrent(display, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
    if (surface != EGL_NO_SURFACE) eglDestroySurface(display, surface);
    if (context != EGL_NO_CONTEXT) eglDestroyContext(display, context);
    eglReleaseThread();
}

QcomMotion::QcomMotion(std::unique_ptr<State> state) : state_(std::move(state)) {}

std::unique_ptr<QcomMotion> QcomMotion::create(uint32_t width, uint32_t height, PictureKind kind, std::string* why) {
    auto state = std::make_unique<State>();
    state->kind = kind;
    state->innerWidth = std::max(width / 2, 1u);
    state->innerHeight = std::max(height / 2, 1u);
    state->columns = (state->innerWidth + kBlock - 1) / kBlock;
    state->rows = (state->innerHeight + kBlock - 1) / kBlock;
    state->width = state->columns * kBlock;
    state->height = state->rows * kBlock;
    State* s = state.get();
    s->thread = std::thread([s] { s->run(); });
    {
        std::unique_lock<std::mutex> lock(s->mutex);
        s->wake.wait(lock, [s] { return s->ready; });
        if (why) *why = s->error;
        if (s->error.empty()) return std::unique_ptr<QcomMotion>(new QcomMotion(std::move(state)));
    }
    s->thread.join();
    return nullptr;
}

QcomMotion::~QcomMotion() {
    {
        std::lock_guard<std::mutex> lock(state_->mutex);
        state_->quit = true;
    }
    state_->wake.notify_all();
    if (state_->thread.joinable()) state_->thread.join();
}

void QcomMotion::push(SearchPicture picture) {
    SearchPicture replaced;  // released outside the lock
    {
        std::lock_guard<std::mutex> lock(state_->mutex);
        replaced = std::move(picture);
        if (state_->error.empty()) {
            std::swap(replaced, state_->next);
            if (!state_->waiting) replaced = {};
            state_->waiting = true;
        }
    }
    if (replaced.fence >= 0) close(replaced.fence);
    state_->wake.notify_all();
}

void QcomMotion::restart() {
    std::lock_guard<std::mutex> lock(state_->mutex);
    state_->restart = true;
    state_->done = {};
}

bool QcomMotion::latest(SearchAnswer* out) {
    std::lock_guard<std::mutex> lock(state_->mutex);
    if (!state_->done.buffer) return false;
    *out = state_->done;
    return true;
}

bool QcomMotion::waitFinished(int64_t id, int64_t timeoutNs) {
    std::unique_lock<std::mutex> lock(state_->mutex);
    const auto matched = [this, id] {
        return id > 0 ? state_->completedId >= id : state_->completedId == id;
    };
    const bool reached = state_->wake.wait_for(
            lock, std::chrono::nanoseconds(std::max<int64_t>(timeoutNs, 0)),
            [this, &matched] { return matched() || state_->quit || state_->finished || !state_->error.empty(); });
    return reached && matched() && state_->error.empty() && !state_->quit;
}

std::string QcomMotion::failure() {
    std::lock_guard<std::mutex> lock(state_->mutex);
    return state_->error;
}

}  // namespace framegen
