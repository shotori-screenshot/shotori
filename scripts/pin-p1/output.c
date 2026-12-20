// Private single-output Sway only. Observe compositor frames because moving
// a layer by its margins can present without submitting a new client buffer.
#define _GNU_SOURCE
#define WLR_USE_UNSTABLE
#include <dlfcn.h>
#include <stdio.h>
#include <wlr/types/wlr_scene.h>
#include <wlr/types/wlr_output.h>
#include <wlr/types/wlr_compositor.h>

static struct wl_listener listener, destroy;

static void detach(struct wl_listener *self, void *data) {
    wl_list_remove(&listener.link);
    wl_list_remove(&self->link);
}

static uint32_t frame;
static void presented(struct wl_listener *unused, void *data) {
    struct wlr_output_event_present *event = data;
    if (event->presented)
        fprintf(stderr, "present %u %ld.%09ld\n", event->commit_seq, event->when.tv_sec,
                event->when.tv_nsec);
}

static void sample(struct wlr_scene_buffer *buffer, int x, int y, void *unused) {
    struct wlr_scene_surface *node = wlr_scene_surface_try_from_buffer(buffer);
    if (!node)
        return;
    struct wlr_surface *s = node->surface;
    pid_t pid;
    wl_client_get_credentials(wl_resource_get_client(s->resource), &pid, NULL, NULL);
    // The uppermost input rectangle belongs to the moving fixture. Track
    // its global edges even when the underlying surface stays fullscreen.
    int count;
    pixman_box32_t *r = pixman_region32_rectangles(&s->input_region, &count);
    if (!count)
        return;
    pixman_box32_t *d = pixman_region32_extents(&s->buffer_damage);
    fprintf(stderr, "layer %u %d %u %d %d %d %d %u %p %d %d %d %d %d %d\n", frame, pid,
            wl_resource_get_id(s->resource), x, y, s->current.width, s->current.height,
            s->current.seq, (void *)buffer->buffer, x + r->x1, y + r->y1, x + r->x2, y + r->y2,
            d->x2 - d->x1, d->y2 - d->y1);
}

bool wlr_scene_output_build_state(struct wlr_scene_output *scene,
                                  struct wlr_output_state *state,
                                  const struct wlr_scene_output_state_options *options) {
    static typeof(&wlr_scene_output_build_state) build;
    if (!build) {
        build = dlsym(RTLD_NEXT, "wlr_scene_output_build_state");
        destroy.notify = detach;
        wl_signal_add(&scene->output->events.destroy, &destroy);
        listener.notify = presented;
        wl_signal_add(&scene->output->events.present, &listener);
    }
    if (!build(scene, state, options))
        return false;
    frame = scene->output->commit_seq + 1;
    wlr_scene_output_for_each_buffer(scene, sample, NULL);
    return true;
}
