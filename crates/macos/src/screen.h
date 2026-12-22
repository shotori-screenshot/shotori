#pragma once
#import <CoreGraphics/CoreGraphics.h>
#include <string.h>

typedef struct {
    uint8_t uuid[16];
    uint32_t id;
    int32_t x, y, width, height;
    uint32_t pixels_w, pixels_h;
} Screen;

static bool identity(CGDirectDisplayID display, uint8_t *bytes) {
    CFUUIDRef uuid = CGDisplayCreateUUIDFromDisplayID(display);
    if (!uuid) return false;
    CFUUIDBytes value = CFUUIDGetUUIDBytes(uuid);
    CFRelease(uuid);
    memcpy(bytes, &value, sizeof(value));
    return true;
}
