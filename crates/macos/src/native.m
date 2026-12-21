// The C ABI mirrors macos.rs. All AppKit window calls run on the main
// thread. Capture also runs in CLI processes without an NSApplication.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <ServiceManagement/ServiceManagement.h>
#import <dispatch/dispatch.h>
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

typedef struct { float x, y, width, height; } ShotoriRect;

// Raw on-screen window geometry in CoreGraphics global points (top-left
// origin, y down), the same space as Screen above. Filtering and focus
// selection stay in Rust so they can be unit-tested off a GUI session.
typedef struct {
    double x, y, width, height, alpha;
    int32_t pid, layer;
    char owner[256];
} ShotoriSnapWindow;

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

// Bounds, layer, alpha and PID need no Screen Recording grant; only the
// title/owner name is privacy-gated, so a missing owner yields "". The
// array is ordered front-to-back. SIZE_MAX reports enumeration failure;
// an empty list is a valid desktop. Preallocated capacity keeps this call
// allocation-free on the Rust side, and truncation (if ever needed) drops
// the least recently stacked windows first.
size_t shotori_windows(ShotoriSnapWindow *windows, size_t capacity) {
    @autoreleasepool {
        NSArray *list = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
            kCGNullWindowID));
        if (!list) return SIZE_MAX;
        size_t used = 0;
        for (NSDictionary *info in list) {
            if (used >= capacity) break;
            NSDictionary *bounds = info[(id)kCGWindowBounds];
            NSNumber *layer = info[(id)kCGWindowLayer];
            NSNumber *pid = info[(id)kCGWindowOwnerPID];
            CGRect rect = CGRectZero;
            if (!bounds || !layer || !pid ||
                !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds, &rect)) continue;
            NSNumber *alpha = info[(id)kCGWindowAlpha];
            ShotoriSnapWindow window = {
                .x = rect.origin.x, .y = rect.origin.y,
                .width = rect.size.width, .height = rect.size.height,
                .alpha = alpha ? alpha.doubleValue : 1.0,
                .pid = pid.intValue, .layer = layer.intValue,
            };
            id owner = info[(id)kCGWindowOwnerName];
            if ([owner isKindOfClass:NSString.class]) {
                const char *name = [(NSString *)owner UTF8String];
                if (name) strlcpy(window.owner, name, sizeof(window.owner));
            }
            windows[used++] = window;
        }
        return used;
    }
}

// Keep asynchronous results in ARC-owned storage. A timeout can race a
// late callback, so only the waiting thread may touch the borrowed buffer.
static int capture(Screen screen, ShotoriRect rect, uint32_t width, uint32_t height, uint8_t *rgba)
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

int shotori_capture(Screen screen, ShotoriRect rect, uint32_t width, uint32_t height, uint8_t *rgba) {
    @autoreleasepool {
        if (@available(macOS 14.0, *)) return capture(screen, rect, width, height, rgba);
        return 2;
    }
}

// NSH embeds a plain NSView. A borderless NSWindow cannot receive the
// keyboard by default, including Escape in a full-display capture.
@interface ShotoriWindow : NSWindow
@property NSInteger slot;
@property BOOL pin;
@property BOOL scrollGrip;
@end
@implementation ShotoriWindow
- (BOOL)canBecomeKeyWindow { return YES; }
@end

void shotori_begin(void) {
    @autoreleasepool {
        static dispatch_once_t once;
        dispatch_once(&once, ^{
            [NSApplication sharedApplication];
            [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
            [NSApp finishLaunching];
        });
    }
}

static void *openSurface(void *view, NSRect frame, int slot, int mode) {
    ShotoriWindow *w = [[ShotoriWindow alloc] initWithContentRect:frame
        styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
    w.slot = slot;
    w.pin = mode == 1;
    w.scrollGrip = mode == 4;
    w.releasedWhenClosed = NO;
    w.hasShadow = NO;
    w.acceptsMouseMovedEvents = YES;
    w.ignoresMouseEvents = mode == 2;
    w.level = w.pin ? NSFloatingWindowLevel : NSScreenSaverWindowLevel;
    w.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                           NSWindowCollectionBehaviorFullScreenAuxiliary;
    if (view) w.contentView = (__bridge NSView *)view;
    if (!view || w.pin || mode == 5) {
        w.opaque = NO;
        w.backgroundColor = NSColor.clearColor;
    }
    [w setFrame:frame display:NO];
    [w makeKeyAndOrderFront:nil];
    [NSApp activateIgnoringOtherApps:YES];
    return (__bridge_retained void *)w;
}

ShotoriRect shotori_edit_display(void *owner, ShotoriRect *pin, float *scale) {
    NSWindow *w = (__bridge NSWindow *)owner;
    NSScreen *screen = w.screen ?: NSScreen.mainScreen;
    NSRect frame = screen.frame;
    *scale = screen.backingScaleFactor;
    *pin = (ShotoriRect){NSMinX(w.frame) - NSMinX(frame), NSMaxY(frame) - NSMaxY(w.frame),
                  NSWidth(w.frame), NSHeight(w.frame)};
    return (ShotoriRect){NSMinX(frame), NSMaxY(frame), NSWidth(frame), NSHeight(frame)};
}

void *shotori_edit_open(void *owner, void *view, ShotoriRect screen) {
    @autoreleasepool {
        NSRect frame = NSMakeRect(screen.x, screen.y - screen.height, screen.width, screen.height);
        void *editor = openSurface(view, frame, 1, 5);
        if (editor) [(__bridge NSWindow *)owner orderOut:nil];
        return editor;
    }
}

void shotori_edit_restore(void *owner, ShotoriRect screen, ShotoriRect pin) {
    NSWindow *w = (__bridge NSWindow *)owner;
    if (pin.width > 0) {
        [w setFrame:NSMakeRect(screen.x + pin.x, screen.y - pin.y - pin.height,
                              pin.width, pin.height) display:YES];
    }
    [w makeKeyAndOrderFront:nil];
}

void *shotori_open(void *view, const char *name, ShotoriRect local, int slot, int mode) {
    @autoreleasepool {
        NSScreen *screen = nil;
        for (NSScreen *candidate in NSScreen.screens) {
            uint8_t bytes[16];
            if (!identity([candidate.deviceDescription[@"NSScreenNumber"] unsignedIntValue], bytes)) continue;
            NSString *uuid = [[NSUUID alloc] initWithUUIDBytes:bytes].UUIDString;
            if (!name || [uuid caseInsensitiveCompare:@(name)] == NSOrderedSame) {
                screen = candidate;
                break;
            }
        }
        if (!screen) return NULL;
        NSRect frame = screen.frame;
        if (mode != 0) {
            frame = NSMakeRect(NSMinX(frame) + local.x, NSMaxY(frame) - local.y - local.height,
                               local.width, local.height);
        }
        return openSurface(view, frame, slot, mode);
    }
}

static NSColor *scrollColor(uint32_t rgba) {
    return [NSColor colorWithSRGBRed:(rgba >> 24) / 255.0 green:((rgba >> 16) & 255) / 255.0
                                blue:((rgba >> 8) & 255) / 255.0 alpha:(rgba & 255) / 255.0];
}

// Keep the entire drawing surface click-through. Only the separate grip
// window may own a drag, including when the pointer crosses the sample.
void shotori_scroll_frame(void *base, void *grip, const ShotoriRect *edges, ShotoriRect chip,
                          uint32_t accent, uint32_t foreground) {
    @autoreleasepool {
        NSWindow *frame = (__bridge NSWindow *)base;
        NSWindow *handle = (__bridge NSWindow *)grip;
        NSMutableArray *lines = [NSMutableArray array];
        for (int i = 0; i < 4; ++i) {
            ShotoriRect r = edges[i];
            if (r.width <= 0 || r.height <= 0) continue;
            NSRect b = NSMakeRect(r.x, NSHeight(frame.frame) - r.y - r.height, r.width, r.height);
            NSView *line = [[NSView alloc] initWithFrame:b];
            line.wantsLayer = YES;
            line.layer.backgroundColor = scrollColor(accent).CGColor;
            [lines addObject:line];
        }
        frame.contentView.subviews = lines;
        if (chip.width <= 0 || chip.height <= 0) {
            [handle orderOut:nil];
            return;
        }
        NSRect b = NSMakeRect(NSMinX(frame.frame) + chip.x, NSMaxY(frame.frame) - chip.y - chip.height,
                              chip.width, chip.height);
        [handle setFrame:b display:YES];
        NSView *face = handle.contentView;
        face.wantsLayer = YES;
        face.layer.cornerRadius = chip.height / 2;
        face.layer.backgroundColor = scrollColor(accent).CGColor;
        if (!face.subviews.count) {
            for (int i = -1; i <= 1; i += 2) {
                NSRect bar = NSMakeRect(chip.width / 2 - 6, chip.height / 2 + i * 2 - 1, 12, 2);
                NSView *line = [[NSView alloc] initWithFrame:bar];
                line.wantsLayer = YES;
                line.layer.backgroundColor = scrollColor(foreground).CGColor;
                [face addSubview:line];
            }
        }
        if (!handle.visible) [handle orderFront:nil];
    }
}

@interface ShotoriPinPanel : NSPanel
@end
@implementation ShotoriPinPanel
- (BOOL)canBecomeKeyWindow { return !self.ignoresMouseEvents; }
@end

bool shotori_panel_colors(uint32_t *colors) {
    @autoreleasepool {
        NSAppearance *appearance = NSApp.effectiveAppearance;
        [appearance performAsCurrentDrawingAppearance:^{
            NSArray *tokens = @[NSColor.windowBackgroundColor, NSColor.labelColor,
                NSColor.secondaryLabelColor, NSColor.controlAccentColor, NSColor.separatorColor];
            for (NSUInteger i = 0; i < tokens.count; i++) {
                NSColor *c = [tokens[i] colorUsingColorSpace:NSColorSpace.sRGBColorSpace];
                colors[i] = ((uint32_t)round(c.redComponent * 255) << 24)
                          | ((uint32_t)round(c.greenComponent * 255) << 16)
                          | ((uint32_t)round(c.blueComponent * 255) << 8)
                          | (uint32_t)round(c.alphaComponent * 255);
            }
        }];
        return [[appearance bestMatchFromAppearancesWithNames:@[NSAppearanceNameAqua,
            NSAppearanceNameDarkAqua]] isEqualToString:NSAppearanceNameDarkAqua];
    }
}

ShotoriRect shotori_panel_anchor(void *owner, ShotoriRect *pin) {
    NSWindow *w = (__bridge NSWindow *)owner;
    NSRect work = (w.screen ?: NSScreen.mainScreen).visibleFrame;
    NSRect f = w.frame;
    *pin = (ShotoriRect){NSMinX(f)-NSMinX(work), NSMaxY(work)-NSMaxY(f), NSWidth(f), NSHeight(f)};
    return (ShotoriRect){NSMinX(work),NSMaxY(work),NSWidth(work),NSHeight(work)};
}

void *shotori_panel_open(void *owner, void *view, ShotoriRect r, bool badge) {
    @autoreleasepool {
        NSWindow *w = (__bridge NSWindow *)owner;
        NSRect bounds = NSMakeRect(r.x, r.y, r.width, r.height);
        ShotoriPinPanel *panel = [[ShotoriPinPanel alloc] initWithContentRect:bounds
            styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
        panel.releasedWhenClosed = NO;
        panel.opaque = NO;
        panel.backgroundColor = NSColor.clearColor;
        panel.hasShadow = YES;
        panel.ignoresMouseEvents = badge;
        panel.acceptsMouseMovedEvents = !badge;
        panel.level = w.level;
        panel.hidesOnDeactivate = !badge;
        panel.contentView = (__bridge NSView *)view;
        [w addChildWindow:panel ordered:NSWindowAbove];
        if (badge) [panel orderFront:nil];
        else [panel makeKeyAndOrderFront:nil];
        return (__bridge_retained void *)panel;
    }
}
bool shotori_panel_active(void *handle) {
    return [(__bridge NSWindow *)handle isKeyWindow];
}
void shotori_panel_move(void *handle, ShotoriRect r) {
    [(__bridge NSWindow *)handle setFrame:NSMakeRect(r.x,r.y,r.width,r.height) display:YES];
}

void shotori_close(void *handle) {
    @autoreleasepool {
        NSWindow *w = (__bridge_transfer NSWindow *)handle;
        [w.parentWindow removeChildWindow:w];
        [w close];
    }
}

void shotori_adjust(void *handle, float opacity, float zoom) {
    NSWindow *w = (__bridge NSWindow *)handle;
    w.alphaValue = opacity;
    if (zoom == 1) return;
    NSRect f = w.frame;
    CGFloat width = MAX(1, f.size.width * zoom);
    CGFloat height = MAX(1, width * f.size.height / f.size.width);
    NSPoint cursor = NSEvent.mouseLocation;
    CGFloat x = cursor.x - (cursor.x - NSMinX(f)) * zoom;
    CGFloat y = cursor.y - (cursor.y - NSMinY(f)) * zoom;
    [w setFrame:NSMakeRect(x, y, width, height) display:YES];
}

typedef struct {
    int slot, kind, modifiers;
    float x, y, delta;
    uint32_t key, typed;
} ShotoriEvent;

static uint32_t scalar(NSString *text) {
    uint32_t ch = 0;
    [text getBytes:&ch maxLength:4 usedLength:NULL encoding:NSUTF32LittleEndianStringEncoding
           options:0 range:NSMakeRange(0, text.length) remainingRange:NULL];
    return ch;
}

// Keep one dequeued event alive until Rust has routed it to NSH or the canvas.
static NSEvent *pendingInput;
void shotori_pin_state(void *handle, float *width, float *height, bool ghost, float side) {
    NSWindow *w = (__bridge NSWindow *)handle;
    NSRect f = w.frame;
    *width = NSWidth(f);
    *height = NSHeight(f);
    NSRect chip = NSMakeRect(NSMaxX(f) - side, NSMaxY(f) - side, side, side);
    w.ignoresMouseEvents = ghost && !NSPointInRect(NSEvent.mouseLocation, chip);
}
void shotori_nudge(void *handle, int dx, int dy) {
    NSWindow *w = (__bridge NSWindow *)handle;
    [w setFrameOrigin:NSMakePoint(NSMinX(w.frame)+dx, NSMinY(w.frame)-dy)];
}
void shotori_resize(void *handle, float width, float height) {
    NSWindow *w = (__bridge NSWindow *)handle;
    NSRect f = w.frame;
    if (width == 0) {
        width = NSHeight(f);
        height = NSWidth(f);
    }
    [w setFrame:NSMakeRect(NSMinX(f), NSMaxY(f) - height, width, height) display:YES];
}
void shotori_pin_drag(void *handle) {
    NSWindow *w = (__bridge NSWindow *)handle;
    if (pendingInput) [w performWindowDragWithEvent:pendingInput];
    pendingInput = nil;
}
void shotori_forward(void) {
    @autoreleasepool {
        if (pendingInput) [NSApp sendEvent:pendingInput];
        pendingInput = nil;
    }
}
void shotori_next(ShotoriEvent *out) {
    @autoreleasepool {
        [NSApp updateWindows];
        NSEvent *e = [NSApp nextEventMatchingMask:NSEventMaskAny
            untilDate:[NSDate dateWithTimeIntervalSinceNow:0.025] inMode:NSDefaultRunLoopMode dequeue:YES];
        pendingInput = e;
        if (!e) return;
        if ([e.window isKindOfClass:ShotoriPinPanel.class]) {
            if (e.type == NSEventTypeKeyDown && e.keyCode == 53) {
                out->kind = 1;
                out->key = 27;
                return;
            }
            [NSApp sendEvent:e];
            return;
        }
        if ([e.window isKindOfClass:ShotoriWindow.class]) {
            ShotoriWindow *w = (ShotoriWindow *)e.window;
            out->slot = (int)w.slot;
            out->x = e.locationInWindow.x;
            // A moving grip needs a stable screen-space drag origin.
            out->y = w.scrollGrip ? -[w convertPointToScreen:e.locationInWindow].y
                                   : NSHeight(w.frame) - e.locationInWindow.y;
            NSEventModifierFlags m = e.modifierFlags;
            out->modifiers = (m & (NSEventModifierFlagCommand | NSEventModifierFlagControl) ? 1 : 0)
                          | (m & NSEventModifierFlagShift ? 2 : 0) | (m & NSEventModifierFlagOption ? 4 : 0);
            switch (e.type) {
                case NSEventTypeKeyDown:
                    out->kind = 1;
                    out->key = scalar([e charactersByApplyingModifiers:0]);
                    out->typed = scalar(e.characters);
                    return;
                case NSEventTypeLeftMouseDown:
                    out->delta = e.clickCount; out->kind = 2;
                    return;
                case NSEventTypeMouseMoved:
                case NSEventTypeLeftMouseDragged: out->kind = 3; return;
                case NSEventTypeLeftMouseUp: out->kind = 4; return;
                case NSEventTypeRightMouseDown: out->kind = 5; return;
                case NSEventTypeScrollWheel:
                    out->kind = 6;
                    out->delta = e.scrollingDeltaY / (e.hasPreciseScrollingDeltas ? 32 : 1);
                    return;
                default: break;
            }
        }
        [NSApp sendEvent:e];
    }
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

// The main app's login item (macOS 13+ SMAppService). Registering the
// app bundle makes LaunchServices start it at login; with macOS's tray
// default that lands in the menu bar. Returns 0 on success or after a
// no-op, 1 on failure with a UTF-8 message copied into `error`.
int shotori_login_item_set(bool enabled, char *error, size_t capacity) {
    @autoreleasepool {
        SMAppService *service = [SMAppService mainAppService];
        SMAppServiceStatus status = service.status;
        if (enabled && (status == SMAppServiceStatusEnabled ||
                        status == SMAppServiceStatusRequiresApproval)) {
            return 0;
        }
        if (!enabled && (status == SMAppServiceStatusNotRegistered ||
                         status == SMAppServiceStatusNotFound)) {
            return 0;
        }
        NSError *failure = nil;
        BOOL ok = enabled ? [service registerAndReturnError:&failure]
                          : [service unregisterAndReturnError:&failure];
        if (ok) return 0;
        if (error && capacity > 0) {
            NSString *message = failure.localizedDescription ?: @"login item update failed";
            strlcpy(error, message.UTF8String ?: "", capacity);
        }
        return 1;
    }
}
