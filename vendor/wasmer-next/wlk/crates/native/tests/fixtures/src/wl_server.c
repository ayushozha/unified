/* A minimal native Wayland server for the GUI acceptance test: wl_shm and a wl_compositor
 * whose first surface commit checksums the attached shm buffer and ends the server. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <wayland-server.h>

static struct wl_display *display;
static struct wl_resource *attached;

static void destroy(struct wl_client *client, struct wl_resource *resource) {
    (void)client;
    wl_resource_destroy(resource);
}

static void attach(struct wl_client *client, struct wl_resource *surface,
                   struct wl_resource *buffer, int32_t x, int32_t y) {
    (void)client, (void)surface, (void)x, (void)y;
    attached = buffer;
}

static void commit(struct wl_client *client, struct wl_resource *surface) {
    (void)client, (void)surface;
    struct wl_shm_buffer *buffer = attached ? wl_shm_buffer_get(attached) : NULL;
    if (!buffer) {
        printf("commit-without-shm-buffer\n");
    } else {
        wl_shm_buffer_begin_access(buffer);
        const uint32_t *pixels = wl_shm_buffer_get_data(buffer);
        int32_t width = wl_shm_buffer_get_width(buffer);
        int32_t height = wl_shm_buffer_get_height(buffer);
        uint32_t sum = 0;
        for (int32_t i = 0; i < width * height; ++i) sum = sum * 31 + pixels[i];
        wl_shm_buffer_end_access(buffer);
        printf("server-checksum=%08x size=%dx%d\n", sum, width, height);
        wl_buffer_send_release(attached);
    }
    fflush(stdout);
    wl_display_terminate(display);
}

static void noop_damage(struct wl_client *c, struct wl_resource *r, int32_t x, int32_t y,
                        int32_t w, int32_t h) {
    (void)c, (void)r, (void)x, (void)y, (void)w, (void)h;
}
static void noop_frame(struct wl_client *c, struct wl_resource *r, uint32_t id) {
    (void)c, (void)r, (void)id;
}
static void noop_region(struct wl_client *c, struct wl_resource *r, struct wl_resource *g) {
    (void)c, (void)r, (void)g;
}
static void noop_int(struct wl_client *c, struct wl_resource *r, int32_t v) {
    (void)c, (void)r, (void)v;
}
static void noop_offset(struct wl_client *c, struct wl_resource *r, int32_t x, int32_t y) {
    (void)c, (void)r, (void)x, (void)y;
}

static const struct wl_surface_interface surface_impl = {
    .destroy = destroy,
    .attach = attach,
    .damage = noop_damage,
    .frame = noop_frame,
    .set_opaque_region = noop_region,
    .set_input_region = noop_region,
    .commit = commit,
    .set_buffer_transform = noop_int,
    .set_buffer_scale = noop_int,
    .damage_buffer = noop_damage,
    .offset = noop_offset,
};

static void create_surface(struct wl_client *client, struct wl_resource *resource, uint32_t id) {
    struct wl_resource *surface =
        wl_resource_create(client, &wl_surface_interface, wl_resource_get_version(resource), id);
    wl_resource_set_implementation(surface, &surface_impl, NULL, NULL);
}

static void create_region(struct wl_client *client, struct wl_resource *resource, uint32_t id) {
    (void)client, (void)resource, (void)id;
}

static const struct wl_compositor_interface compositor_impl = {
    .create_surface = create_surface,
    .create_region = create_region,
};

static void bind_compositor(struct wl_client *client, void *data, uint32_t version, uint32_t id) {
    (void)data;
    struct wl_resource *resource = wl_resource_create(client, &wl_compositor_interface, version, id);
    wl_resource_set_implementation(resource, &compositor_impl, NULL, NULL);
}

int main(void) {
    display = wl_display_create();
    if (!display || wl_display_init_shm(display) != 0) return 70;
    wl_global_create(display, &wl_compositor_interface, 4, NULL, bind_compositor);
    const char *name = wl_display_add_socket_auto(display);
    if (!name) return 71;
    printf("socket=%s\n", name);
    fflush(stdout);
    wl_display_run(display);
    wl_display_destroy(display);
    return 0;
}
