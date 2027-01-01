// The C ABI mirrors macos.rs. All AppKit window calls run on the main
// thread. Capture also runs in CLI processes without an NSApplication.
#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <UserNotifications/UserNotifications.h>
#import <dispatch/dispatch.h>
#import <unistd.h>
#import <stdbool.h>
#import <math.h>
#import <string.h>

#import "screen.h"

typedef struct { float x, y, width, height; } ShotoriRect;

// Raw on-screen window geometry in CoreGraphics global points (top-left
// origin, y down), the same space as Screen above. Filtering and focus
// selection stay in Rust so they can be unit-tested off a GUI session.
typedef struct {
    double x, y, width, height, alpha;
    int32_t pid, layer;
    char owner[256];
} ShotoriSnapWindow;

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
    // Activate before ordering the window front. A pin opens right after
    // the capture overlay closes; ordering it front while the accessory
    // app has no key window can leave it non-key after activation, so
    // Escape and shortcuts never reach the pin event loop.
    [NSApp activateIgnoringOtherApps:YES];
    [w makeKeyAndOrderFront:nil];
    [w makeKeyWindow];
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

@interface ShotoriRecordGrip : NSPanel
@end
@implementation ShotoriRecordGrip
- (BOOL)canBecomeKeyWindow { return NO; }
@end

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
        // A recording must leave keyboard focus with the application being
        // demonstrated. The border ignores all input and the HUD only takes clicks.
        // OCR uses the captured display's usable area (below the menu bar).
        if (mode == 9) {
            NSRect work = screen.visibleFrame;
            frame.origin.x = NSMidX(work) - local.width / 2;
            frame.origin.y = NSMaxY(work) - local.height - 14;
        }
        if (mode == 6 || mode == 7 || mode == 8 || mode == 9) {
            Class panelClass = mode == 8 ? ShotoriRecordGrip.class : NSPanel.class;
            NSPanel *panel = [[panelClass alloc] initWithContentRect:frame
                styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
                backing:NSBackingStoreBuffered defer:NO];
            if (!panel) return NULL;
            panel.releasedWhenClosed = NO;
            panel.hidesOnDeactivate = NO;
            panel.hasShadow = NO;
            panel.opaque = NO;
            panel.backgroundColor = NSColor.clearColor;
            panel.ignoresMouseEvents = mode == 7 || mode == 9;
            panel.acceptsMouseMovedEvents = YES;
            panel.level = NSScreenSaverWindowLevel;
            panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                                       NSWindowCollectionBehaviorFullScreenAuxiliary;
            if (view) panel.contentView = (__bridge NSView *)view;
            [panel setFrame:frame display:NO];
            if (mode != 8) [panel orderFrontRegardless];
            [CATransaction flush];
            return (__bridge_retained void *)panel;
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
void shotori_frame(void *base, void *grip, const ShotoriRect *edges, ShotoriRect chip,
                          uint32_t accent, uint32_t foreground, uint32_t background, uint32_t border) {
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
        if (!handle) return;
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
        BOOL recording = [handle isKindOfClass:ShotoriRecordGrip.class];
        face.layer.backgroundColor = scrollColor(recording ? background : accent).CGColor;
        if (recording) {
            face.layer.borderWidth = 1;
            face.layer.borderColor = scrollColor(border).CGColor;
        }
        if (recording && !face.subviews.count) {
            for (int x = -3; x <= 3; x++) {
                for (int y = -1; y <= 1; y += 2) {
                    NSRect dot = NSMakeRect(chip.width / 2 + x * 5 - 1.25,
                                            chip.height / 2 + y * 2.5 - 1.25, 2.5, 2.5);
                    NSView *v = [[NSView alloc] initWithFrame:dot];
                    v.wantsLayer = YES;
                    v.layer.cornerRadius = 1.25;
                    v.layer.backgroundColor = scrollColor(foreground).CGColor;
                    [face addSubview:v];
                }
            }
        } else if (!face.subviews.count) {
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
        NSAppearance *appearance = [NSApplication sharedApplication].effectiveAppearance;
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
        // Window ordering is committed by the main run loop. The save flow
        // closes the full-screen overlay and then blocks waiting for the
        // `--file-dialog` child, so without this flush the frozen overlay
        // stays on screen above the child's NSSavePanel and the picker times
        // out after two minutes.
        [CATransaction flush];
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
        if ([e.window isKindOfClass:ShotoriRecordGrip.class]) {
            // The grip moves underneath the pointer. Local deltas would
            // subtract the previous movement from the next drag event.
            NSPoint p = [e.window convertPointToScreen:e.locationInWindow];
            out->slot = 2;
            out->x = p.x;
            out->y = -p.y;
            switch (e.type) {
                case NSEventTypeLeftMouseDown: out->kind = 2; return;
                case NSEventTypeLeftMouseDragged: out->kind = 3; return;
                case NSEventTypeLeftMouseUp: out->kind = 4; return;
                default: [NSApp sendEvent:e]; return;
            }
        }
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

bool shotori_copy_file(const char *path) {
    @autoreleasepool {
        NSURL *url = [NSURL fileURLWithFileSystemRepresentation:path isDirectory:NO relativeToURL:nil];
        if (!url) return false;
        NSPasteboard *board = NSPasteboard.generalPasteboard;
        [board clearContents];
        return [board writeObjects:@[url]];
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

// Local notifications under Shotori's own identity. The disposable
// `--notify` helper has no running NSApplication, so wait on semaphores for
// the authorization and delivery XPC replies (they arrive on
// UserNotifications' private queue). Returns 1 when accepted, 0 when the
// caller is not an app bundle (development CLI binaries) and -1 on failure
// with a UTF-8 reason copied into `error`.
int shotori_notify(const char *title, const char *body, char *error, size_t capacity) {
    @autoreleasepool {
        if (NSBundle.mainBundle.bundleIdentifier.length == 0) return 0;
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        __block BOOL authorized = NO;
        dispatch_semaphore_t ready = dispatch_semaphore_create(0);
        [center requestAuthorizationWithOptions:(UNAuthorizationOptionAlert | UNAuthorizationOptionSound)
                              completionHandler:^(BOOL granted, NSError *failure) {
            (void)failure;
            authorized = granted;
            dispatch_semaphore_signal(ready);
        }];
        // First use shows the system permission prompt; give the user time to answer.
        if (dispatch_semaphore_wait(ready, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(30 * NSEC_PER_SEC))) != 0) {
            if (error && capacity > 0) {
                strlcpy(error, "notification authorization timed out", capacity);
            }
            return -1;
        }
        if (!authorized) {
            if (error && capacity > 0) {
                strlcpy(error, "notification permission denied", capacity);
            }
            return -1;
        }
        UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
        content.title = [NSString stringWithUTF8String:title] ?: @"";
        content.body = [NSString stringWithUTF8String:body] ?: @"";
        // A nil trigger delivers immediately. The system daemon owns the
        // request, so this short-lived helper can exit after acceptance.
        UNNotificationRequest *request = [UNNotificationRequest
            requestWithIdentifier:NSUUID.UUID.UUIDString
                          content:content
                          trigger:nil];
        __block BOOL accepted = NO;
        dispatch_semaphore_t sent = dispatch_semaphore_create(0);
        [center addNotificationRequest:request withCompletionHandler:^(NSError *failure) {
            accepted = failure == nil;
            dispatch_semaphore_signal(sent);
        }];
        if (dispatch_semaphore_wait(sent, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(5 * NSEC_PER_SEC))) != 0) {
            if (error && capacity > 0) {
                strlcpy(error, "notification delivery timed out", capacity);
            }
            return -1;
        }
        if (!accepted) {
            if (error && capacity > 0) {
                strlcpy(error, "notification request rejected", capacity);
            }
            return -1;
        }
        return 1;
    }
}

// Screen Recording permission guide. Before macOS 27.3 the Screen &
// System Audio Recording list accepts a real .app bundle drop while its
// window is active, so the guide docks a non-activating card beside the
// Settings window and drags the app row as a file URL. macOS 27.3
// removed drag-to-add and refuses dropped bundles: there the card opens
// the pane, asks TCC to register the bundle, and tells the user to flip
// the switch or use the list's "+" button. Polling preflight lets
// capture continue as soon as the grant appears.

// macOS 27.3 stopped accepting app drops in the Screen & System Audio
// Recording list (adding is handled by "+" or the TCC request prompt).
static bool screenRecordingDragSupported(void) {
    return ![[NSProcessInfo processInfo]
        isOperatingSystemAtLeastVersion:(NSOperatingSystemVersion){27, 3, 0}];
}

static NSURL *screenRecordingSettingsURL(void) {
    return [NSURL URLWithString:
        @"x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_ScreenCapture"];
}

static void openScreenRecordingSettings(void) {
    NSWorkspace *workspace = NSWorkspace.sharedWorkspace;
    if ([workspace openURL:screenRecordingSettingsURL()]) return;
    NSURL *legacy = [NSURL URLWithString:
        @"x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"];
    if (legacy) [workspace openURL:legacy];
}

static NSRunningApplication *settingsApplication(void) {
    return [NSRunningApplication
        runningApplicationsWithBundleIdentifier:@"com.apple.systempreferences"].firstObject;
}

// Bring Settings forward cooperatively so its list remains the active drop
// target; called when the card first docks and whenever a drag begins.
static void activateSettings(void) {
    NSRunningApplication *settings = settingsApplication();
    if (!settings) return;
    if (@available(macOS 14.0, *)) {
        NSRunningApplication *selfApp = NSRunningApplication.currentApplication;
        if (selfApp) [settings activateFromApplication:selfApp options:0];
    } else {
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wdeprecated-declarations"
        [settings activateWithOptions:NSApplicationActivateIgnoringOtherApps];
#pragma clang diagnostic pop
    }
}

// AppKit frame of the largest on-screen Settings window, or NSZeroRect
// before it appears. CGWindow bounds are top-left origin; AppKit global
// coordinates are bottom-left relative to the main display.
static NSRect settingsWindowFrame(void) {
    NSRunningApplication *settings = settingsApplication();
    NSScreen *main = NSScreen.screens.firstObject;
    if (!settings || !main) return NSZeroRect;
    CFArrayRef windows = CGWindowListCopyWindowInfo(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        kCGNullWindowID);
    if (!windows) return NSZeroRect;
    NSArray<NSDictionary *> *list = CFBridgingRelease(windows);
    CGFloat mainHeight = NSHeight(main.frame);
    NSRect best = NSZeroRect;
    CGFloat bestArea = 0;
    for (NSDictionary *info in list) {
        if ([info[(id)kCGWindowOwnerPID] intValue] != settings.processIdentifier) continue;
        if ([info[(id)kCGWindowLayer] intValue] != 0) continue;
        NSDictionary *bounds = info[(id)kCGWindowBounds];
        CGFloat x = [bounds[@"X"] doubleValue];
        CGFloat y = [bounds[@"Y"] doubleValue];
        CGFloat width = [bounds[@"Width"] doubleValue];
        CGFloat height = [bounds[@"Height"] doubleValue];
        if (width < 200 || height < 200 || width * height <= bestArea) continue;
        bestArea = width * height;
        best = NSMakeRect(x, mainHeight - y - height, width, height);
    }
    return best;
}

static NSURL *guideDragURL(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    NSURL *url = bundle.bundleURL;
    if ([url.pathExtension isEqualToString:@"app"]) return url;
    // A development binary has no .app wrapper. Drag the executable TCC
    // records instead of the build directory mainBundle points at.
    return bundle.executableURL ?: url;
}

static NSString *guideAppName(void) {
    NSBundle *bundle = NSBundle.mainBundle;
    NSString *name = bundle.infoDictionary[@"CFBundleDisplayName"];
    if (!name.length) name = bundle.infoDictionary[@"CFBundleName"];
    if (!name.length) name = bundle.bundleURL.lastPathComponent;
    if ([name.pathExtension isEqualToString:@"app"]) {
        name = name.stringByDeletingPathExtension;
    }
    return name.length ? name : @"Shotori";
}

@interface ShotoriPermissionIconView : NSView <NSDraggingSource>
@property (nonatomic, strong) NSImage *icon;
@property (nonatomic, strong) NSURL *dragURL;
@property (nonatomic, copy) NSString *appName;
@property (nonatomic, copy) void (^onWillDrag)(void);
@end

@implementation ShotoriPermissionIconView
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    (void)event;
    return YES;
}
- (void)resetCursorRects {
    [self addCursorRect:self.bounds cursor:NSCursor.openHandCursor];
}
- (void)drawRect:(NSRect)dirtyRect {
    (void)dirtyRect;
    NSRect box = NSInsetRect(self.bounds, 0.5, 0.5);
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:box xRadius:7 yRadius:7];
    [[NSColor controlBackgroundColor] setFill];
    [path fill];
    [[NSColor separatorColor] setStroke];
    path.lineWidth = 1;
    [path stroke];
    const CGFloat side = 26;
    NSRect iconRect = NSMakeRect(8, round((NSHeight(self.bounds) - side) / 2), side, side);
    [self.icon drawInRect:iconRect fromRect:NSZeroRect
               operation:NSCompositingOperationSourceOver fraction:1.0
         respectFlipped:YES hints:nil];
    if (!self.appName.length) return;
    NSDictionary<NSAttributedStringKey, id> *attrs = @{
        NSFontAttributeName: [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold],
        NSForegroundColorAttributeName: NSColor.labelColor,
    };
    NSSize size = [self.appName sizeWithAttributes:attrs];
    NSPoint point = NSMakePoint(NSMaxX(iconRect) + 8,
        round((NSHeight(self.bounds) - size.height) / 2));
    [self.appName drawAtPoint:point withAttributes:attrs];
}
- (NSImage *)snapshot {
    NSBitmapImageRep *rep = [self bitmapImageRepForCachingDisplayInRect:self.bounds];
    if (!rep) return self.icon ?: [[NSImage alloc] initWithSize:self.bounds.size];
    [self cacheDisplayInRect:self.bounds toBitmapImageRep:rep];
    NSImage *image = [[NSImage alloc] initWithSize:self.bounds.size];
    [image addRepresentation:rep];
    return image;
}
// Start the drag straight from mouse-down like a Finder row; the row is
// a drag source, not a click target, so no press state or drag threshold
// can swallow the gesture. NSURL on the pasteboard writes the file URL
// plus legacy file-name types System Settings expects for an .app drop.
- (void)mouseDown:(NSEvent *)event {
    if (!self.dragURL) return;
    if (self.onWillDrag) self.onWillDrag();
    NSDraggingItem *item =
        [[NSDraggingItem alloc] initWithPasteboardWriter:self.dragURL];
    [item setDraggingFrame:self.bounds contents:[self snapshot]];
    NSDraggingSession *session =
        [self beginDraggingSessionWithItems:@[item] event:event source:self];
    session.animatesToStartingPositionsOnCancelOrFail = YES;
    session.draggingFormation = NSDraggingFormationNone;
}
- (NSDragOperation)draggingSession:(NSDraggingSession *)session
    sourceOperationMaskForDraggingContext:(NSDraggingContext)context {
    (void)session;
    (void)context;
    return NSDragOperationCopy;
}
- (void)draggingSession:(NSDraggingSession *)session willBeginAt:(NSPoint)screenPoint {
    (void)session;
    (void)screenPoint;
    self.alphaValue = 0.35;
}
- (void)draggingSession:(NSDraggingSession *)session endedAt:(NSPoint)screenPoint
              operation:(NSDragOperation)operation {
    (void)session;
    (void)screenPoint;
    (void)operation;
    self.alphaValue = 1.0;
}
@end

@interface ShotoriPermissionContentView : NSView
@end
@implementation ShotoriPermissionContentView
- (BOOL)isFlipped { return YES; }
@end

static NSTextField *guideLabel(NSString *value, NSFont *font, NSColor *color,
                               CGFloat width, CGFloat *outHeight) {
    NSTextField *label = [NSTextField labelWithString:value];
    label.font = font;
    label.textColor = color;
    label.lineBreakMode = NSLineBreakByWordWrapping;
    label.maximumNumberOfLines = 0;
    label.selectable = NO;
    NSRect bounds = [value boundingRectWithSize:NSMakeSize(width, CGFLOAT_MAX)
        options:NSStringDrawingUsesLineFragmentOrigin
        attributes:@{NSFontAttributeName: font}];
    CGFloat height = ceil(NSHeight(bounds)) + 2;
    label.frame = NSMakeRect(0, 0, width, height);
    if (outHeight) *outHeight = height;
    return label;
}

@interface ShotoriGuideButton : NSButton
@end
@implementation ShotoriGuideButton
// The card lives in a non-activating panel while Settings is active, so
// its buttons must consume the very first click.
- (BOOL)acceptsFirstMouse:(NSEvent *)event {
    (void)event;
    return YES;
}
@end

static NSButton *guideButton(NSString *title, id target, SEL action) {
    ShotoriGuideButton *button = [[ShotoriGuideButton alloc] initWithFrame:NSZeroRect];
    button.title = title;
    button.target = target;
    button.action = action;
    button.bezelStyle = NSBezelStyleRounded;
    [button sizeToFit];
    NSRect frame = button.frame;
    frame.size.width = MAX(NSWidth(frame) + 24, 72);
    frame.size.height = 30;
    button.frame = frame;
    return button;
}

@interface ShotoriGuidePanel : NSPanel
@property (nonatomic, copy) void (^onCancel)(void);
@end

@implementation ShotoriGuidePanel
- (BOOL)canBecomeKey { return YES; }
- (BOOL)canBecomeMain { return NO; }
- (void)keyDown:(NSEvent *)event {
    if (event.keyCode == 53) {
        if (self.onCancel) self.onCancel();
        return;
    }
    [super keyDown:event];
}
- (void)cancelOperation:(id)sender {
    (void)sender;
    if (self.onCancel) self.onCancel();
}
@end

@interface ShotoriPermissionGuide : NSObject
@property (nonatomic, strong) ShotoriGuidePanel *panel;
@property (nonatomic, assign) BOOL granted;
@property (nonatomic, assign) BOOL dismissed;
@property (nonatomic, assign) BOOL activated;
@end

@implementation ShotoriPermissionGuide
- (instancetype)initWithTitle:(NSString *)title message:(NSString *)message
    openLabel:(NSString *)openLabel quitLabel:(NSString *)quitLabel {
    self = [super init];
    if (!self) return nil;

    const CGFloat width = 500;
    const CGFloat pad = 18;
    const CGFloat inner = width - pad * 2;
    const CGFloat rowHeight = 38;
    const BOOL draggable = screenRecordingDragSupported();

    CGFloat titleHeight = 0;
    NSTextField *titleLabel = guideLabel(title,
        [NSFont systemFontOfSize:15 weight:NSFontWeightSemibold],
        NSColor.labelColor, inner, &titleHeight);
    CGFloat messageHeight = 0;
    NSTextField *messageLabel = guideLabel(message, [NSFont systemFontOfSize:12.5],
        NSColor.secondaryLabelColor, inner, &messageHeight);
    CGFloat rowY = pad + titleHeight + 4 + messageHeight + 14;
    CGFloat footerHeight = draggable ? rowHeight : 30;
    CGFloat height = rowY + footerHeight + pad;

    ShotoriGuidePanel *panel = [[ShotoriGuidePanel alloc]
        initWithContentRect:NSMakeRect(0, 0, width, height)
        styleMask:NSWindowStyleMaskBorderless | NSWindowStyleMaskNonactivatingPanel
        backing:NSBackingStoreBuffered defer:NO];
    panel.releasedWhenClosed = NO;
    panel.opaque = NO;
    panel.backgroundColor = NSColor.clearColor;
    panel.hasShadow = YES;
    panel.level = NSFloatingWindowLevel;
    panel.hidesOnDeactivate = NO;
    panel.becomesKeyOnlyIfNeeded = NO;
    panel.movableByWindowBackground = NO;
    panel.collectionBehavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
                               NSWindowCollectionBehaviorFullScreenAuxiliary |
                               NSWindowCollectionBehaviorIgnoresCycle;
    __weak ShotoriPermissionGuide *weakSelf = self;
    panel.onCancel = ^{
        weakSelf.dismissed = YES;
    };

    ShotoriPermissionContentView *content =
        [[ShotoriPermissionContentView alloc] initWithFrame:NSMakeRect(0, 0, width, height)];
    content.wantsLayer = YES;
    content.layer.cornerRadius = 14;
    content.layer.borderWidth = 1;
    content.layer.masksToBounds = YES;
    [panel.effectiveAppearance performAsCurrentDrawingAppearance:^{
        content.layer.backgroundColor = NSColor.windowBackgroundColor.CGColor;
        content.layer.borderColor = NSColor.separatorColor.CGColor;
    }];
    panel.contentView = content;

    if (draggable) {
        NSImage *icon = NSApp.applicationIconImage;
        if (!icon) icon = [NSImage imageNamed:NSImageNameApplicationIcon];
        NSString *appName = guideAppName();
        NSSize nameSize = [appName sizeWithAttributes:@{
            NSFontAttributeName: [NSFont systemFontOfSize:13 weight:NSFontWeightSemibold],
        }];
        CGFloat pillWidth = MAX(132, 8 + 26 + 8 + ceil(nameSize.width) + 14);
        ShotoriPermissionIconView *iconView = [[ShotoriPermissionIconView alloc]
            initWithFrame:NSMakeRect(pad, rowY, pillWidth, rowHeight)];
        iconView.icon = icon;
        iconView.dragURL = guideDragURL();
        iconView.appName = appName;
        iconView.onWillDrag = ^{
            ShotoriPermissionGuide *strongSelf = weakSelf;
            if (!strongSelf) return;
            strongSelf.activated = YES;
            activateSettings();
        };
        [content addSubview:iconView];
    }

    titleLabel.frame = NSMakeRect(pad, pad, inner, titleHeight);
    messageLabel.frame = NSMakeRect(pad, pad + titleHeight + 4, inner, messageHeight);
    [content addSubview:titleLabel];
    [content addSubview:messageLabel];

    NSButton *quit = guideButton(quitLabel, self, @selector(quitGuide:));
    NSButton *open = guideButton(openLabel, self, @selector(openSettings:));
    CGFloat openX = width - pad - NSWidth(open.frame);
    CGFloat quitX = openX - 8 - NSWidth(quit.frame);
    CGFloat buttonY = rowY + (footerHeight - NSHeight(open.frame)) / 2;
    quit.frame = NSMakeRect(quitX, buttonY, NSWidth(quit.frame), NSHeight(quit.frame));
    open.frame = NSMakeRect(openX, buttonY, NSWidth(open.frame), NSHeight(open.frame));
    [content addSubview:quit];
    [content addSubview:open];

    NSScreen *screen = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    if (screen) {
        NSRect visible = screen.visibleFrame;
        [panel setFrame:NSMakeRect(round(NSMidX(visible) - width / 2),
            round(NSMinY(visible) + NSHeight(visible) * 0.16), width, height) display:NO];
    } else {
        [panel center];
    }
    self.panel = panel;
    return self;
}
// Keep the card beside Settings so its list and "+" button stay clear.
// Prefer the right side, then left, below and above before falling back
// to overlaying the Settings window's bottom-right corner.
- (NSRect)dockedFrameForSettings:(NSRect)settings {
    NSScreen *screen = nil;
    CGFloat bestOverlap = 0;
    for (NSScreen *candidate in NSScreen.screens) {
        NSRect overlap = NSIntersectionRect(candidate.frame, settings);
        CGFloat area = NSWidth(overlap) * NSHeight(overlap);
        if (area > bestOverlap) {
            bestOverlap = area;
            screen = candidate;
        }
    }
    if (!screen) screen = NSScreen.mainScreen ?: NSScreen.screens.firstObject;
    NSSize size = self.panel.frame.size;
    if (!screen) {
        return NSMakeRect(round(NSMaxX(settings) - size.width - 28),
            round(NSMinY(settings) + 28), size.width, size.height);
    }
    NSRect visible = screen.visibleFrame;
    CGFloat margin = 8;
    BOOL (^fits)(NSRect) = ^BOOL(NSRect rect) {
        return NSMinX(rect) >= NSMinX(visible) + margin &&
               NSMaxX(rect) <= NSMaxX(visible) - margin &&
               NSMinY(rect) >= NSMinY(visible) + margin &&
               NSMaxY(rect) <= NSMaxY(visible) - margin;
    };
    const CGFloat gap = 16;
    const CGFloat anchorY = NSMinY(settings) + 28;
    NSRect candidates[4] = {
        NSMakeRect(NSMaxX(settings) + gap, anchorY, size.width, size.height),
        NSMakeRect(NSMinX(settings) - gap - size.width, anchorY, size.width, size.height),
        NSMakeRect(NSMidX(settings) - size.width / 2,
            NSMinY(settings) - gap - size.height, size.width, size.height),
        NSMakeRect(NSMidX(settings) - size.width / 2,
            NSMaxY(settings) + gap, size.width, size.height),
    };
    for (int i = 0; i < 4; i++) {
        if (fits(candidates[i])) {
            return NSMakeRect(round(NSMinX(candidates[i])), round(NSMinY(candidates[i])),
                size.width, size.height);
        }
    }
    CGFloat minX = NSMinX(visible) + 12;
    CGFloat minY = NSMinY(visible) + 12;
    CGFloat maxX = MAX(minX, NSMaxX(visible) - size.width - 12);
    CGFloat maxY = MAX(minY, NSMaxY(visible) - size.height - 12);
    CGFloat x = MIN(MAX(NSMaxX(settings) - size.width - 28, minX), maxX);
    CGFloat y = MIN(MAX(NSMinY(settings) + 28, minY), maxY);
    return NSMakeRect(round(x), round(y), size.width, size.height);
}
- (void)trackSettingsWindow {
    NSRect settings = settingsWindowFrame();
    if (NSIsEmptyRect(settings)) return;
    if (!self.activated) {
        self.activated = YES;
        activateSettings();
    }
    NSRect frame = [self dockedFrameForSettings:settings];
    if (!NSEqualRects(self.panel.frame, frame)) {
        [self.panel setFrame:frame display:YES];
    }
}
// Non-activating card + plain event pump: System Settings must stay the
// active application while the user drags, and a modal app window would
// make Shotori active instead (Settings' list then refuses the drop).
- (bool)run {
    if (CGPreflightScreenCaptureAccess()) {
        self.granted = YES;
        return true;
    }
    openScreenRecordingSettings();
    [self.panel orderFrontRegardless];
    if (!screenRecordingDragSupported()) {
        // 27.3 no longer accepts the drag, so ask TCC to register this
        // bundle in the list (it appears with its switch off). Keep the
        // call off the main thread: it may wait on the system prompt
        // while the Settings window and guide stay usable.
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            CGRequestScreenCaptureAccess();
        });
    }
    while (!self.granted && !self.dismissed) {
        @autoreleasepool {
            NSEvent *event = [NSApp nextEventMatchingMask:NSEventMaskAny
                untilDate:[NSDate dateWithTimeIntervalSinceNow:0.05]
                inMode:NSDefaultRunLoopMode dequeue:YES];
            if (event) [NSApp sendEvent:event];
            if (CGPreflightScreenCaptureAccess()) {
                self.granted = YES;
                break;
            }
            [self trackSettingsWindow];
        }
    }
    [self.panel orderOut:nil];
    return self.granted;
}
- (void)openSettings:(id)sender {
    (void)sender;
    openScreenRecordingSettings();
    activateSettings();
}
- (void)quitGuide:(id)sender {
    (void)sender;
    self.dismissed = YES;
}
@end

bool shotori_screen_recording_granted(void) {
    @autoreleasepool {
        return CGPreflightScreenCaptureAccess();
    }
}

// False from macOS 27.3, where the Settings list no longer accepts app
// bundles dropped from a drag source.
bool shotori_screen_recording_drag_supported(void) {
    @autoreleasepool {
        return screenRecordingDragSupported();
    }
}

// True once access is granted while the guide is open; false when the user
// quits or closes it.
bool shotori_screen_recording_guide(const char *title, const char *message,
                                    const char *open_label, const char *quit_label) {
    @autoreleasepool {
        if (CGPreflightScreenCaptureAccess()) return true;
        shotori_begin();
        NSString *heading = title ? [NSString stringWithUTF8String:title] : nil;
        NSString *body = message ? [NSString stringWithUTF8String:message] : nil;
        NSString *open = open_label ? [NSString stringWithUTF8String:open_label] : nil;
        NSString *quit = quit_label ? [NSString stringWithUTF8String:quit_label] : nil;
        ShotoriPermissionGuide *guide = [[ShotoriPermissionGuide alloc]
            initWithTitle:heading ?: @"Shotori"
                  message:body ?: @""
                openLabel:open ?: @""
               quitLabel:quit ?: @""];
        return [guide run];
    }
}
