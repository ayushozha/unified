/* A minimal Wayland wl_shm client: registry, memfd pool, buffer, surface attach and commit. */
#define _GNU_SOURCE
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>

enum { WIDTH = 64, HEIGHT = 32, STRIDE = WIDTH * 4, SIZE = STRIDE * HEIGHT };

static struct wl_compositor *compositor;
static struct wl_shm *shm;

static void global(void *data, struct wl_registry *registry, uint32_t name, const char *interface,
                   uint32_t version) {
    (void)data, (void)version;
    if (strcmp(interface, wl_compositor_interface.name) == 0)
        compositor = wl_registry_bind(registry, name, &wl_compositor_interface, 4);
    else if (strcmp(interface, wl_shm_interface.name) == 0)
        shm = wl_registry_bind(registry, name, &wl_shm_interface, 1);
}

static void global_remove(void *data, struct wl_registry *registry, uint32_t name) {
    (void)data, (void)registry, (void)name;
}

static const struct wl_registry_listener registry_listener = {global, global_remove};

int main(void) {
    struct wl_display *display = wl_display_connect(NULL);
    if (!display) {
        perror("wl_display_connect");
        return 70;
    }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    wl_display_roundtrip(display);
    printf("globals=%d\n", compositor != NULL && shm != NULL);
    if (!compositor || !shm) return 71;

    int fd = memfd_create("wl-shm-pool", MFD_CLOEXEC);
    if (fd < 0 || ftruncate(fd, SIZE) != 0) return 72;
    uint32_t *pixels = mmap(NULL, SIZE, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    if (pixels == MAP_FAILED) return 73;
    uint32_t sum = 0;
    for (int i = 0; i < WIDTH * HEIGHT; ++i) {
        pixels[i] = 0xff000000u | (uint32_t)(i * 2654435761u >> 8);
        sum = sum * 31 + pixels[i];
    }
    printf("client-checksum=%08x size=%dx%d\n", sum, WIDTH, HEIGHT);

    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, SIZE);
    struct wl_buffer *buffer =
        wl_shm_pool_create_buffer(pool, 0, WIDTH, HEIGHT, STRIDE, WL_SHM_FORMAT_ARGB8888);
    struct wl_surface *surface = wl_compositor_create_surface(compositor);
    wl_surface_attach(surface, buffer, 0, 0);
    wl_surface_damage(surface, 0, 0, WIDTH, HEIGHT);
    wl_surface_commit(surface);
    /* The server ends at this commit; the round trip sees it go. */
    int done = wl_display_roundtrip(display);
    printf("roundtrip-after-commit=%s\n", done >= 0 ? "ok" : "server-gone");
    fflush(stdout);
    return 0;
}
