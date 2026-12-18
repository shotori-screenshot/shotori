// The C ABI mirrors macos.rs. All AppKit window calls run on GPUI's main
// thread. Capture also runs in CLI processes without an NSApplication.
#import <AppKit/AppKit.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <objc/runtime.h>
#import <unistd.h>
#import <stdbool.h>
#import <math.h>
#import <string.h>

typedef struct {
    uint8_t uuid[16];
    uint32_t id;
    int32_t x, y, width, height;
    uint32_t pixels_w, pixels_h;
} Screen;

typedef struct { float x, y, width, height; } Rect;

static bool identity(CGDirectDisplayID display, uint8_t *bytes) {
    CFUUIDRef uuid = CGDisplayCreateUUIDFromDisplayID(display);
    if (!uuid) return false;
    CFUUIDBytes value = CFUUIDGetUUIDBytes(uuid);
    CFRelease(uuid);
    memcpy(bytes, &value, sizeof(value));
    return true;
}

size_t shotori_screens(Screen *screens, size_t capacity) {
    CGDirectDisplayID ids[32];
    uint32_t count = 0;
    if (CGGetActiveDisplayList(32, ids, &count) != kCGErrorSuccess || count > capacity) return 0;
    size_t used = 0;
    for (uint32_t i = 0; i < count; i++) {
        CGDirectDisplayID display = ids[i];
        if (CGDisplayMirrorsDisplay(display) != kCGNullDirectDisplay) continue;
        CGRect bounds = CGDisplayBounds(display);
        CGDisplayModeRef mode = CGDisplayCopyDisplayMode(display);
        if (!mode || CGRectIsEmpty(bounds)) {
            if (mode) CGDisplayModeRelease(mode);
            continue;
        }
        // A rotated display's mode can still describe the unrotated panel.
        double scale = (double)CGDisplayModeGetPixelWidth(mode) / CGDisplayModeGetWidth(mode);
        CGDisplayModeRelease(mode);
        if (!isfinite(scale) || scale <= 0 || scale > 16) continue;
        Screen screen = {.id = display, .x = bounds.origin.x, .y = bounds.origin.y,
            .width = bounds.size.width, .height = bounds.size.height,
            .pixels_w = round(bounds.size.width * scale),
            .pixels_h = round(bounds.size.height * scale)};
        if (identity(display, screen.uuid)) screens[used++] = screen;
    }
    return used;
}

// Keep asynchronous results in ARC-owned storage. A timeout can race a
// late callback, so only the waiting thread may touch the borrowed buffer.
static int capture(Screen screen, Rect rect, uint32_t width, uint32_t height, uint8_t *rgba)
    API_AVAILABLE(macos(14.0)) {
    if (!CGPreflightScreenCaptureAccess() && !CGRequestScreenCaptureAccess()) return 1;
    dispatch_semaphore_t ready = dispatch_semaphore_create(0);
    __block id result = nil;
    __block int status = 4;
    [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
        completionHandler:^(SCShareableContent *content, NSError *error) {
        SCDisplay *target = nil;
        for (SCDisplay *display in content.displays) {
            if (display.displayID == screen.id) target = display;
        }
        uint8_t current[16];
        if (!target || !identity(screen.id, current) || memcmp(current, screen.uuid, 16) ||
            target.width != screen.width || target.height != screen.height) {
            if (error) status = (int)error.code;
            dispatch_semaphore_signal(ready);
            return;
        }
        NSMutableArray *excluded = [NSMutableArray array];
        for (SCWindow *window in content.windows) {
            if (window.owningApplication.processID == getpid()) [excluded addObject:window];
        }
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:excluded];
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        config.showsCursor = NO;
        config.sourceRect = CGRectMake(rect.x, rect.y, rect.width, rect.height);
        config.width = width;
        config.height = height;
        [SCScreenshotManager captureImageWithFilter:filter configuration:config
            completionHandler:^(CGImageRef image, NSError *failure) {
            if (image) result = (__bridge id)image;
            else if (failure) status = (int)failure.code;
            dispatch_semaphore_signal(ready);
        }];
    }];
    if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC))) return 3;
    if (!result) return status ?: 4;

    CGColorSpaceRef space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    if (!space) return 5;
    CGContextRef context = CGBitmapContextCreate(rgba, width, height, 8, (size_t)width * 4,
        space, kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(space);
    if (!context) return 5;
    CGRect bounds = CGRectMake(0, 0, width, height);
    CGContextSetRGBFillColor(context, 0, 0, 0, 1);
    CGContextFillRect(context, bounds);
    CGContextDrawImage(context, bounds, (__bridge CGImageRef)result);
    CGContextRelease(context);
    return 0;
}

int shotori_capture(Screen screen, Rect rect, uint32_t width, uint32_t height, uint8_t *rgba) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) return capture(screen, rect, width, height, rgba);
        return 2;
    }
}

bool shotori_surface(void *view, bool overlay, int placement, float x, float y) {
    NSWindow *window = ((__bridge NSView *)view).window;
    NSScreen *screen = window.screen;
    if (!screen) return false;
    NSRect frame = window.frame;
    window.styleMask = NSWindowStyleMaskBorderless;
    window.hasShadow = NO;
    // GPUI uses an NSPanel for floating windows. Pins must survive
    // switching back to the application underneath.
    window.hidesOnDeactivate = NO;
    window.level = overlay ? NSPopUpMenuWindowLevel : NSFloatingWindowLevel;
    window.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                                NSWindowCollectionBehaviorFullScreenAuxiliary;
    if (placement == 0) {
        frame = screen.frame;
    } else {
        NSRect area = placement == 1 ? screen.frame : screen.visibleFrame;
        frame.origin.x = placement == 1 ? NSMinX(area) + x : NSMidX(area) - NSWidth(frame) / 2;
        frame.origin.y = NSMaxY(area) - y - NSHeight(frame);
    }
    [window setFrame:frame display:NO];
    return true;
}

// AppKit ignores mouse events per window. Re-evaluate while outside our
// controls too, since a click-through window receives no mouseMoved events.
static char timerKey, regionsKey;
static void updateInput(NSWindow *window) {
    NSArray *regions = objc_getAssociatedObject(window, &regionsKey);
    NSPoint p = window.mouseLocationOutsideOfEventStream;
    p.y = NSHeight(window.frame) - p.y;
    for (NSValue *value in regions) {
        if (NSPointInRect(p, value.rectValue)) {
            window.ignoresMouseEvents = NO;
            return;
        }
    }
    window.ignoresMouseEvents = YES;
}

bool shotori_regions(void *view, const Rect *rects, size_t count) {
    NSWindow *window = ((__bridge NSView *)view).window;
    if (!window) return false;
    NSMutableArray *regions = [NSMutableArray arrayWithCapacity:count];
    for (size_t i = 0; i < count; i++) {
        Rect r = rects[i];
        [regions addObject:[NSValue valueWithRect:NSMakeRect(r.x, r.y, r.width, r.height)]];
    }
    objc_setAssociatedObject(window, &regionsKey, regions, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
    NSTimer *timer = objc_getAssociatedObject(window, &timerKey);
    if (!count) {
        [timer invalidate];
        objc_setAssociatedObject(window, &timerKey, nil, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        window.ignoresMouseEvents = YES;
    } else if (!timer) {
        __weak NSWindow *weakWindow = window;
        timer = [NSTimer timerWithTimeInterval:1.0 / 60 repeats:YES block:^(NSTimer *sender) {
            NSWindow *live = weakWindow;
            if (!live) [sender invalidate];
            else if (!NSEvent.pressedMouseButtons) updateInput(live);
        }];
        objc_setAssociatedObject(window, &timerKey, timer, OBJC_ASSOCIATION_RETAIN_NONATOMIC);
        [NSRunLoop.mainRunLoop addTimer:timer forMode:NSRunLoopCommonModes];
    }
    if (!NSEvent.pressedMouseButtons) updateInput(window);
    return true;
}

bool shotori_copy(const uint8_t *bytes, size_t len, bool image) {
    @autoreleasepool {
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        if (image) return [board setData:[NSData dataWithBytes:bytes length:len] forType:NSPasteboardTypePNG];
        NSString *text = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
        return text && [board setString:text forType:NSPasteboardTypeString];
    }
}

void *shotori_paste(int kind, const uint8_t **data, size_t *len) {
    @autoreleasepool {
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        NSArray *types = @[NSPasteboardTypePNG, NSPasteboardTypeTIFF, NSPasteboardTypeString,
                           @"public.jpeg", @"org.webmproject.webp", @"com.microsoft.bmp"];
        NSData *value = kind == 2 ? [[board stringForType:NSPasteboardTypeString]
            dataUsingEncoding:NSUTF8StringEncoding] : [board dataForType:types[kind]];
        if (!value.length || value.length > 512 * 1024 * 1024) return NULL;
        *data = value.bytes;
        *len = value.length;
        return (__bridge_retained void *)value;
    }
}

void shotori_release(void *owner) {
    CFRelease(owner);
}
