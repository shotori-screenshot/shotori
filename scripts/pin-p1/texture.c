// Count NSH's creation of GDK memory textures, not GPU driver transfers.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <time.h>
#include <gtk/gtk.h>
GdkTexture *gdk_memory_texture_new(int w, int h, GdkMemoryFormat format, GBytes *bytes,
                                   gsize stride) {
    static typeof(&gdk_memory_texture_new) create;
    if (!create)
        create = dlsym(RTLD_NEXT, "gdk_memory_texture_new");
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    fprintf(stderr, "texture %ld.%09ld %d %d\n", t.tv_sec, t.tv_nsec, w, h);
    return create(w, h, format, bytes, stride);
}
