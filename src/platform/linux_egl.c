/*
 * An OpenGL driver for libEGL that stands for Mesa and loads it at the first
 * real use. Every web process asks for a display when it starts, and that
 * alone brings Mesa and LLVM into it, but without a graphics card only WebGL
 * ever draws with them. Used on those machines (see `linux_egl.rs`). Compiled
 * by `build.rs` and embedded in the browser.
 */
#include <dlfcn.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

/*
 * What libEGL and a driver know of each other, version 0.2: the needed part of
 * `glvnd/libeglabi.h` in libglvnd, Copyright (c) 2013, NVIDIA CORPORATION (its
 * licence is in THIRD-PARTY-NOTICES.md). Declared here because the header
 * comes in a package of its own.
 */
enum { ABI_MAJOR = 0, ABI_MINOR = 2 };

struct from_libegl {
    void *before[7];
    void (*set_error)(int32_t error);
    /* Four more. */
};

struct from_driver {
    void *(*get_platform_display)(uint32_t platform, void *native, const intptr_t *attributes);
    uint32_t (*supports_api)(uint32_t api);
    const char *(*get_vendor_string)(int name);
    void *(*get_proc_address)(const char *name);
    void *(*get_dispatch_address)(const char *name);
    void (*set_dispatch_index)(const char *name, int index);
    void *optional[5];
};

typedef uint32_t Main(uint32_t version, const struct from_libegl *, void *vendor, struct from_driver *);

/* From the Khronos registry of EGL. */
enum {
    EGL_SUCCESS = 0x3000,
    EGL_NOT_INITIALIZED = 0x3001,
    EGL_VERSION = 0x3054,
    EGL_EXTENSIONS = 0x3055,
    EGL_OPENGL_ES_API = 0x30A0,
    EGL_OPENGL_API = 0x30A2,
    EGL_PLATFORM_SURFACELESS_MESA = 0x31DD,
};

/* What Mesa says without a display. Whoever uses any of it gets Mesa's own answer. */
static const char PLATFORMS[] =
    "EGL_EXT_platform_device EGL_EXT_explicit_device EGL_EXT_platform_wayland EGL_KHR_platform_wayland"
    " EGL_EXT_platform_x11 EGL_KHR_platform_x11 EGL_EXT_platform_xcb EGL_MESA_platform_gbm EGL_KHR_platform_gbm"
    " EGL_MESA_platform_surfaceless";
static const char CLIENT_EXTENSIONS[] =
    "EGL_EXT_client_extensions EGL_EXT_device_base EGL_EXT_device_enumeration EGL_EXT_device_query"
    " EGL_EXT_platform_base EGL_KHR_client_get_all_proc_addresses EGL_KHR_debug";
/* Of what Mesa can do in every version, the part that the engine looks for when it starts. */
static const char DISPLAY_EXTENSIONS[] =
    "EGL_KHR_create_context EGL_KHR_fence_sync EGL_KHR_image_base EGL_KHR_no_config_context"
    " EGL_KHR_surfaceless_context EGL_KHR_wait_sync";

/* The functions that take a display first, and those that libEGL looks up when it loads a driver. */
#define FUNCTIONS(DO) \
    DO(eglBindAPI) DO(eglBindTexImage) DO(eglChooseConfig) DO(eglClientWaitSync) DO(eglClientWaitSyncKHR) \
    DO(eglCopyBuffers) DO(eglCreateContext) DO(eglCreateImage) DO(eglCreateImageKHR) \
    DO(eglCreatePbufferFromClientBuffer) DO(eglCreatePbufferSurface) DO(eglCreatePixmapSurface) \
    DO(eglCreatePlatformPixmapSurface) DO(eglCreatePlatformPixmapSurfaceEXT) DO(eglCreatePlatformWindowSurface) \
    DO(eglCreatePlatformWindowSurfaceEXT) DO(eglCreateSync) DO(eglCreateSync64KHR) DO(eglCreateSyncKHR) \
    DO(eglCreateWindowSurface) DO(eglDebugMessageControlKHR) DO(eglDestroyContext) DO(eglDestroyImage) \
    DO(eglDestroyImageKHR) DO(eglDestroySurface) DO(eglDestroySync) DO(eglDestroySyncKHR) \
    DO(eglDupNativeFenceFDANDROID) DO(eglExportDMABUFImageMESA) DO(eglExportDMABUFImageQueryMESA) \
    DO(eglGetConfigAttrib) DO(eglGetConfigs) DO(eglGetDisplayDriverConfig) DO(eglGetDisplayDriverName) \
    DO(eglGetError) DO(eglGetMscRateANGLE) DO(eglGetSyncAttrib) DO(eglGetSyncAttribKHR) \
    DO(eglGetSyncValuesCHROMIUM) DO(eglInitialize) DO(eglLabelObjectKHR) DO(eglMakeCurrent) \
    DO(eglPresentationTimeANDROID) DO(eglQueryContext) DO(eglQueryDebugKHR) DO(eglQueryDevicesEXT) \
    DO(eglQueryDisplayAttribEXT) DO(eglQueryDmaBufFormatsEXT) DO(eglQueryDmaBufModifiersEXT) DO(eglQueryString) \
    DO(eglQuerySupportedCompressionRatesEXT) DO(eglQuerySurface) DO(eglReleaseTexImage) DO(eglReleaseThread) \
    DO(eglSetBlobCacheFuncsANDROID) DO(eglSetDamageRegionKHR) DO(eglSignalSyncKHR) DO(eglSurfaceAttrib) \
    DO(eglSwapBuffers) DO(eglSwapBuffersWithDamageEXT) DO(eglSwapBuffersWithDamageKHR) DO(eglSwapInterval) \
    DO(eglTerminate) DO(eglWaitClient) DO(eglWaitGL) DO(eglWaitNative) DO(eglWaitSync) DO(eglWaitSyncKHR)

#define ID(name) ID_##name,
#define NAME(name) #name,
enum { FUNCTIONS(ID) COUNT };
static const char *const names[] = { FUNCTIONS(NAME) };

/*
 * All of them take at most six numbers or pointers. x86_64 and aarch64 pass
 * those in whole registers, whatever their size, so one type fits every
 * function; `build.rs` leaves this library out for other processors.
 */
typedef uintptr_t Word;
typedef Word Function(Word, Word, Word, Word, Word, Word);

static const struct from_libegl *libegl;
static void *vendor;
static uint32_t version;

/* `loading` protects what follows until `state` says READY or FAILED; after that nothing changes. */
static pthread_mutex_t loading = PTHREAD_MUTEX_INITIALIZER;
static enum { WAITING, READY, FAILED } _Atomic state;
static struct from_driver mesa;
static Function *targets[COUNT];
static void *mesa_display;
static int display_given;
/* What libEGL told its driver before there was one. It has some fifty functions of its own. */
static struct { char *name; int index; } told[128];
static size_t told_count;

/* Its address is the display given to the engine; Mesa's own takes its place in every call. */
static char stand_in;

static int load_mesa(void) {
    void *library = dlopen("libEGL_mesa.so.0", RTLD_LAZY);
    Main *start = library ? (Main *)dlsym(library, "__egl_Main") : NULL;
    if (!start || !start(version, libegl, vendor, &mesa))
        return 0;
    for (int i = 0; i < COUNT; i++)
        targets[i] = (Function *)mesa.get_proc_address(names[i]);
    for (size_t i = 0; i < told_count; i++) {
        mesa.set_dispatch_index(told[i].name, told[i].index);
        free(told[i].name);
    }
    if (!display_given)
        return 1;
    /* Whoever has the stand-in initialised it already. */
    mesa_display = mesa.get_platform_display(EGL_PLATFORM_SURFACELESS_MESA, NULL, NULL);
    Function *initialize = targets[ID_eglInitialize];
    return mesa_display && initialize && initialize((Word)mesa_display, 0, 0, 0, 0, 0);
}

static int have_mesa(void) {
    if (state == WAITING) {
        pthread_mutex_lock(&loading);
        if (state == WAITING)
            state = load_mesa() ? READY : FAILED;
        pthread_mutex_unlock(&loading);
    }
    return state == READY;
}

/* What needs no driver: the check of a web process that starts, and the end of one that never drew. */
static int answer(int id, Word display, Word a, Word b, Word *result) {
    int ours = display == (Word)&stand_in;
    switch (id) {
    case ID_eglInitialize:
        if (!ours || state == FAILED)
            return 0;
        if (a)
            *(int32_t *)a = 1;
        if (b)
            *(int32_t *)b = 5;
        *result = 1;
        return 1;
    case ID_eglQueryString:
        if (a == EGL_EXTENSIONS && !display)
            *result = (Word)CLIENT_EXTENSIONS;
        else if (a == EGL_EXTENSIONS && ours)
            *result = (Word)DISPLAY_EXTENSIONS;
        else if (a == EGL_VERSION && ours)
            *result = (Word)"1.5";
        else
            return 0;
        return 1;
    case ID_eglGetError:
        *result = EGL_SUCCESS;
        return 1;
    case ID_eglReleaseThread:
    case ID_eglTerminate:
        *result = 1;
        return 1;
    }
    return 0;
}

static Word call(int id, Word a, Word b, Word c, Word d, Word e, Word f) {
    Word result;
    if (state != READY && answer(id, a, b, c, &result))
        return result;
    if (!have_mesa() || !targets[id]) {
        libegl->set_error(EGL_NOT_INITIALIZED);
        return 0;
    }
    return targets[id](a == (Word)&stand_in ? (Word)mesa_display : a, b, c, d, e, f);
}

#define FORWARDER(name) \
    static Word name(Word a, Word b, Word c, Word d, Word e, Word f) { return call(ID_##name, a, b, c, d, e, f); }
#define POINTER(name) name,
FUNCTIONS(FORWARDER)
static Function *const forwarders[] = { FUNCTIONS(POINTER) };

static void *get_proc_address(const char *name) {
    for (int i = 0; i < COUNT; i++)
        if (!strcmp(name, names[i]))
            return state == READY && !targets[i] ? NULL : (void *)forwarders[i];
    /* The rest never sees a display. Before the first use libEGL only looks here for other names of
     * the functions above. */
    return state == READY ? mesa.get_proc_address(name) : NULL;
}

static void *get_platform_display(uint32_t platform, void *native, const intptr_t *attributes) {
    int plain = platform == EGL_PLATFORM_SURFACELESS_MESA && !native && !attributes;
    if (plain) {
        pthread_mutex_lock(&loading);
        /* The engine asks once when it starts. Who asks again wants to draw, and to know what Mesa can do. */
        int first = state == WAITING && !display_given;
        display_given |= first;
        pthread_mutex_unlock(&loading);
        if (first)
            return &stand_in;
    }
    if (!have_mesa())
        return NULL;
    return plain && mesa_display ? &stand_in : mesa.get_platform_display(platform, native, attributes);
}

static uint32_t supports_api(uint32_t api) {
    return api == EGL_OPENGL_API || api == EGL_OPENGL_ES_API;
}

static const char *get_vendor_string(int name) {
    return name == 0 ? PLATFORMS : NULL;
}

static void *get_dispatch_address(const char *name) {
    return have_mesa() ? mesa.get_dispatch_address(name) : NULL;
}

static void set_dispatch_index(const char *name, int index) {
    pthread_mutex_lock(&loading);
    int keep = state == WAITING && told_count < sizeof told / sizeof *told;
    if (keep && (told[told_count].name = strdup(name)))
        told[told_count++].index = index;
    pthread_mutex_unlock(&loading);
    if (!keep && have_mesa())
        mesa.set_dispatch_index(name, index);
}

__attribute__((visibility("default")))
uint32_t __egl_Main(uint32_t their_version, const struct from_libegl *exports, void *info,
                    struct from_driver *driver) {
    if (their_version >> 16 != ABI_MAJOR || (their_version & 0xFFFF) < ABI_MINOR)
        return 0;
    /* Mesa may know a later version, whose tables are longer than these. */
    version = ABI_MAJOR << 16 | ABI_MINOR;
    libegl = exports;
    vendor = info;
    driver->get_platform_display = get_platform_display;
    driver->supports_api = supports_api;
    driver->get_vendor_string = get_vendor_string;
    driver->get_proc_address = get_proc_address;
    driver->get_dispatch_address = get_dispatch_address;
    driver->set_dispatch_index = set_dispatch_index;
    return 1;
}
