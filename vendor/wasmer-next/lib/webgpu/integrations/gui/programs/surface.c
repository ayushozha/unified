// A window drawn on with WebGPU: three frames, red, then green, then blue.
//
// On the headless window system the frames go to whoever keeps them; in a
// real window they are shown. A real window nobody can see (covered,
// minimised, behind a locked screen) has no frames to give: the program says
// so and ends, which is not the host's failure.
//
// With `--frames-told` it also asks to be told when each frame reached the
// display, and says of how many it was: a host that cannot tell says nothing.
//
// Needs wasmer-webgpu's header and guest library: `make gui-programs`.

#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <wasmer/gui.h>
#include <webgpu/wasix_retained_presentation.h>
#include <webgpu/webgpu_wasix.h>

#define CHECK(condition)                                                        \
    do {                                                                        \
        if (!(condition)) {                                                     \
            fprintf(stderr, "%s:%d: %s failed\n", __FILE__, __LINE__, #condition); \
            exit(1);                                                            \
        }                                                                       \
    } while (0)

#define OK(call) CHECK((call) == WGUIStatus_Success)

#define FRAMES 3
#define PATIENCE_NS 10000000000ull
#define TOLD_PATIENCE_NS 2000000000ull

static WGUIInstance gui;
static uint32_t width, height;
static int resized;
static int unseen;
static int told;
static uint64_t buffer[2 * WGUI_MAX_EVENT_SIZE / 8];

static uint64_t now(void) {
    uint64_t time = 0;
    OK(wguiInstanceGetTime(gui, &time));
    return time;
}

// Reads what has happened to the window.
static void pump(void) {
    for (;;) {
        size_t written = 0;
        OK(wguiInstancePollEvents(gui, buffer, sizeof buffer, &written));
        if (written == 0) {
            return;
        }
        const WGUIEventHeader* event = wguiEventFirst(buffer, written);
        for (; event != NULL; event = wguiEventNext(buffer, written, event)) {
            if (event->type == WGUIEventType_WindowResized) {
                const WGUIWindowResizedEvent* size = (const WGUIWindowResizedEvent*)event;
                width = size->width;
                height = size->height;
                resized = 1;
            } else if (event->type == WGUIEventType_WindowFlagsChanged) {
                const WGUIWindowFlagsChangedEvent* change = (const WGUIWindowFlagsChangedEvent*)event;
                unseen = (change->flags & (WGUIWindowFlags_Occluded | WGUIWindowFlags_Minimized)) != 0;
            } else if (event->type == WGUIEventType_WindowFramePresented) {
                const WGUIWindowFramePresentedEvent* shown = (const WGUIWindowFramePresentedEvent*)event;
                CHECK(shown->frame < FRAMES);
                CHECK(shown->presentTimestamp != 0 && shown->presentTimestamp <= now());
                // Shown after it was presented and before now, or never (0).
                CHECK(shown->displayedTimestamp == 0 ||
                      (shown->displayedTimestamp >= shown->presentTimestamp && shown->displayedTimestamp <= now()));
                told++;
            }
        }
    }
}

static void on_adapter(WGPURequestAdapterStatus status, WGPUAdapter adapter, WGPUStringView message, void* userdata1,
                       void* userdata2) {
    (void)userdata2;
    if (status != WGPURequestAdapterStatus_Success)
        fprintf(stderr, "no adapter: %.*s\n", (int)message.length, message.data);
    *(WGPUAdapter*)userdata1 = adapter;
}

static void on_device(WGPURequestDeviceStatus status, WGPUDevice device, WGPUStringView message, void* userdata1,
                      void* userdata2) {
    (void)userdata2;
    if (status != WGPURequestDeviceStatus_Success)
        fprintf(stderr, "no device: %.*s\n", (int)message.length, message.data);
    *(WGPUDevice*)userdata1 = device;
}

static void on_error(WGPUDevice const* device, WGPUErrorType type, WGPUStringView message, void* userdata1,
                     void* userdata2) {
    (void)device; (void)userdata1; (void)userdata2;
    fprintf(stderr, "WebGPU error (type %d): %.*s\n", (int)type, (int)message.length, message.data);
    exit(1);
}

static void wait_for(WGPUInstance instance, WGPUFuture future) {
    WGPUFutureWaitInfo info = { future, false };
    CHECK(wgpuInstanceWaitAny(instance, 1, &info, UINT64_MAX) == WGPUWaitStatus_Success);
}

static void configure(WGPUSurface surface, WGPUDevice device, WGPUTextureFormat format, WGPUCompositeAlphaMode alpha) {
    WGPUSurfaceConfiguration configuration = WGPU_SURFACE_CONFIGURATION_INIT;
    configuration.device = device;
    configuration.format = format;
    configuration.usage = WGPUTextureUsage_RenderAttachment;
    configuration.width = width;
    configuration.height = height;
    configuration.alphaMode = alpha;
    configuration.presentMode = WGPUPresentMode_Fifo;
    wgpuSurfaceConfigure(surface, &configuration);
    resized = 0;
}

static void clear(WGPUDevice device, WGPUQueue queue, WGPUTexture texture, WGPUColor color) {
    WGPUTextureView view = wgpuTextureCreateView(texture, NULL);
    WGPURenderPassColorAttachment attachment = WGPU_RENDER_PASS_COLOR_ATTACHMENT_INIT;
    attachment.view = view;
    attachment.loadOp = WGPULoadOp_Clear;
    attachment.storeOp = WGPUStoreOp_Store;
    attachment.clearValue = color;
    WGPURenderPassDescriptor descriptor = WGPU_RENDER_PASS_DESCRIPTOR_INIT;
    descriptor.colorAttachmentCount = 1;
    descriptor.colorAttachments = &attachment;
    WGPUCommandEncoder encoder = wgpuDeviceCreateCommandEncoder(device, NULL);
    WGPURenderPassEncoder pass = wgpuCommandEncoderBeginRenderPass(encoder, &descriptor);
    wgpuRenderPassEncoderEnd(pass);
    wgpuRenderPassEncoderRelease(pass);
    WGPUCommandBuffer commands = wgpuCommandEncoderFinish(encoder, NULL);
    wgpuQueueSubmit(queue, 1, &commands);
    wgpuCommandBufferRelease(commands);
    wgpuCommandEncoderRelease(encoder);
    wgpuTextureViewRelease(view);
}

static void on_work_done(WGPUQueueWorkDoneStatus status, WGPUStringView message, void* userdata1,
                         void* userdata2) {
    (void)message; (void)userdata2;
    *(WGPUQueueWorkDoneStatus*)userdata1 = status;
}

static void check_retained(WGPUInstance instance, WGPUDevice device, WGPUQueue queue, WGPUSurface surface) {
    CHECK(wgpuRetainedPresentationGetCapabilities(surface, device) == WGPU_RETAINED_PRESENTATION_LAYERS_RGBA8);
    WGPUTexture backing = wgpuRetainedPresentationCreateBacking(device, 16, 16);
    CHECK(backing != NULL);
    CHECK(wgpuRetainedPresentationBackingIsWritable(backing) == 1);

    clear(device, queue, backing, (WGPUColor){ 0, 1, 0, 1 });
    WGPUQueueWorkDoneStatus status = 0;
    WGPUQueueWorkDoneCallbackInfo callback = WGPU_QUEUE_WORK_DONE_CALLBACK_INFO_INIT;
    callback.mode = WGPUCallbackMode_WaitAnyOnly;
    callback.callback = on_work_done;
    callback.userdata1 = &status;
    wait_for(instance, wgpuQueueOnSubmittedWorkDone(queue, callback));
    CHECK(status == WGPUQueueWorkDoneStatus_Success);

    WGPURetainedPresentationLayer layers[] = {
        {
            .node = 1, .kind = WGPURetainedPresentationLayerKind_Color,
            .width = width, .height = height, .clipWidth = width, .clipHeight = height,
            .red = 1, .alpha = 1,
        },
        {
            .node = 2, .texture = backing, .kind = WGPURetainedPresentationLayerKind_NearestTexture,
            .x = 8, .y = 8, .width = 16, .height = 16, .clipWidth = width, .clipHeight = height,
            .sourceWidth = 1, .sourceHeight = 1,
        },
    };
    WGPURetainedPresentationTransaction update = {
        .generation = 1, .revision = 1, .layerCount = 2, .layers = layers, .scale = 1,
    };
    CHECK(wgpuRetainedPresentationCommit(surface, &update) == 1);
    CHECK(wgpuRetainedPresentationBackingIsWritable(backing) == 0);

    update.baseRevision = 2;
    update.revision = 3;
    CHECK(wgpuRetainedPresentationCommit(surface, &update) == 0);
    update.baseRevision = 1;
    update.revision = 2;
    layers[1].x = 24;
    CHECK(wgpuRetainedPresentationCommit(surface, &update) == 1);
    wgpuTextureRelease(backing);
    printf("committed retained color and texture layers\n");
}

int main(int argc, char** argv) {
    const bool retained = argc == 2 && strcmp(argv[1], "--retained") == 0;
    const bool frames_told = argc == 2 && strcmp(argv[1], "--frames-told") == 0;
    setvbuf(stdout, NULL, _IOLBF, 0);
    OK(wguiCreateInstance(NULL, &gui));
    if (frames_told) {
        OK(wguiInstanceSetEventMask(gui, WGUIEventClass_Default | WGUIEventClass_Presentation));
    }
    WGUIWindowDescriptor window_descriptor = WGUI_WINDOW_DESCRIPTOR_INIT;
    window_descriptor.title.data = "wasmer-gui surface test";
    window_descriptor.options = WGUIWindowOptions_LogicalUnits;
    window_descriptor.width = 320;
    window_descriptor.height = 200;
    WGUIWindow window = 0;
    OK(wguiInstanceCreateWindow(gui, &window_descriptor, &window));
    // A window is there once it has said how big it is.
    pump();
    CHECK(width != 0 && height != 0);

    char selector[128];
    size_t selector_length = 0;
    OK(wguiWindowGetSurfaceSelector(window, selector, sizeof selector, &selector_length));

    static const WGPUInstanceFeatureName kFeatures[] = { WGPUInstanceFeatureName_TimedWaitAny };
    WGPUInstanceDescriptor instance_descriptor = WGPU_INSTANCE_DESCRIPTOR_INIT;
    instance_descriptor.requiredFeatureCount = 1;
    instance_descriptor.requiredFeatures = kFeatures;
    WGPUInstance instance = wgpuCreateInstance(&instance_descriptor);
    CHECK(instance != NULL);

    WGPUWasixSurfaceSourceCanvas source = WGPU_WASIX_SURFACE_SOURCE_CANVAS_INIT;
    source.selector = (WGPUStringView){ selector, selector_length };
    WGPUSurfaceDescriptor surface_descriptor = WGPU_SURFACE_DESCRIPTOR_INIT;
    surface_descriptor.nextInChain = &source.chain;
    WGPUSurface surface = wgpuInstanceCreateSurface(instance, &surface_descriptor);
    CHECK(surface != NULL);

    WGPUAdapter adapter = NULL;
    WGPURequestAdapterOptions adapter_options = WGPU_REQUEST_ADAPTER_OPTIONS_INIT;
    adapter_options.compatibleSurface = surface;
    WGPURequestAdapterCallbackInfo adapter_callback = WGPU_REQUEST_ADAPTER_CALLBACK_INFO_INIT;
    adapter_callback.mode = WGPUCallbackMode_WaitAnyOnly;
    adapter_callback.callback = on_adapter;
    adapter_callback.userdata1 = &adapter;
    wait_for(instance, wgpuInstanceRequestAdapter(instance, &adapter_options, adapter_callback));
    CHECK(adapter != NULL);

    WGPUDevice device = NULL;
    WGPUDeviceDescriptor device_descriptor = WGPU_DEVICE_DESCRIPTOR_INIT;
    device_descriptor.uncapturedErrorCallbackInfo.callback = on_error;
    WGPURequestDeviceCallbackInfo device_callback = WGPU_REQUEST_DEVICE_CALLBACK_INFO_INIT;
    device_callback.mode = WGPUCallbackMode_WaitAnyOnly;
    device_callback.callback = on_device;
    device_callback.userdata1 = &device;
    wait_for(instance, wgpuAdapterRequestDevice(adapter, &device_descriptor, device_callback));
    CHECK(device != NULL);
    WGPUQueue queue = wgpuDeviceGetQueue(device);

    WGPUSurfaceCapabilities capabilities = WGPU_SURFACE_CAPABILITIES_INIT;
    CHECK(wgpuSurfaceGetCapabilities(surface, adapter, &capabilities) == WGPUStatus_Success);
    CHECK(capabilities.formatCount != 0 && capabilities.alphaModeCount != 0);
    WGPUTextureFormat format = capabilities.formats[0];
    WGPUCompositeAlphaMode alpha = capabilities.alphaModes[0];
    wgpuSurfaceCapabilitiesFreeMembers(capabilities);
    configure(surface, device, format, alpha);
    if (retained) {
        check_retained(instance, device, queue, surface);
    }
    printf("drawing on the window\n");

    static const WGPUColor kColors[FRAMES] = { { 1, 0, 0, 1 }, { 0, 1, 0, 1 }, { 0, 0, 1, 1 } };
    uint64_t started = now();
    int presented = 0;
    while (presented < FRAMES) {
        pump();
        if (unseen) {
            break;
        }
        if (now() - started > PATIENCE_NS) {
            fprintf(stderr, "no frame to draw to within ten seconds\n");
            return 1;
        }
        if (resized && width != 0 && height != 0) {
            configure(surface, device, format, alpha);
        }

        WGPUSurfaceTexture frame = WGPU_SURFACE_TEXTURE_INIT;
        wgpuSurfaceGetCurrentTexture(surface, &frame);
        if (frame.status == WGPUSurfaceGetCurrentTextureStatus_Timeout) {
            // Nothing to draw to right now. The host has already held this
            // thread back.
            continue;
        }
        if (frame.status == WGPUSurfaceGetCurrentTextureStatus_Outdated ||
            frame.status == WGPUSurfaceGetCurrentTextureStatus_Lost) {
            if (frame.texture) wgpuTextureRelease(frame.texture);
            configure(surface, device, format, alpha);
            continue;
        }
        CHECK(frame.status == WGPUSurfaceGetCurrentTextureStatus_SuccessOptimal ||
              frame.status == WGPUSurfaceGetCurrentTextureStatus_SuccessSuboptimal);

        clear(device, queue, frame.texture, kColors[presented]);
        CHECK(wgpuSurfacePresent(surface) == WGPUStatus_Success);
        wgpuTextureRelease(frame.texture);
        presented++;
    }
    if (presented == FRAMES) {
        printf("presented %d frames\n", presented);
        if (frames_told) {
            // A host that follows frames to the display tells of each within
            // a refresh or two. One that cannot never does, so not for long.
            uint64_t since = now();
            while (told < FRAMES && now() - since < TOLD_PATIENCE_NS) {
                WGUIWaitReasons reasons = 0;
                OK(wguiInstanceWaitEvents(gui, TOLD_PATIENCE_NS / 20, &reasons));
                pump();
            }
            printf("told what became of %d frames\n", told);
        }
    } else {
        printf("unseen: the window cannot be seen, so not every frame was presented\n");
    }

    wgpuSurfaceUnconfigure(surface);
    wgpuSurfaceRelease(surface);
    wgpuQueueRelease(queue);
    wgpuDeviceRelease(device);
    wgpuAdapterRelease(adapter);
    wgpuInstanceRelease(instance);
    wguiWindowDestroy(window);
    wguiInstanceDestroy(gui);
    printf("done\n");
    return 0;
}
