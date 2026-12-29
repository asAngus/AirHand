// Active only while the focused, interactive remote canvas requests system shortcuts.
#import <AppKit/AppKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ApplicationServices/ApplicationServices.h>

typedef bool (*AHForwardKey)(const void *, uint16_t, bool, bool, bool, bool);
@interface AHSystemKeys : NSObject {
@public
    __weak NSWindow *window;
    CFMachPortRef tap;
    CFRunLoopSourceRef source;
    const void *receiver;
    AHForwardKey forward;
    BOOL held[128];
}
@end
@implementation AHSystemKeys
- (void)dealloc {
    if (tap) { CGEventTapEnable(tap, false); CFMachPortInvalidate(tap); CFRelease(tap); }
    if (source) { CFRunLoopSourceInvalidate(source); CFRelease(source); }
}
@end

static bool front(AHSystemKeys *keys) {
    NSWindow *w = keys->window;
    return w && NSApp.active && w.keyWindow && w.visible && !w.miniaturized && !w.attachedSheet;
}

static CGEventRef filter(CGEventTapProxy proxy, CGEventType type, CGEventRef event, void *context) {
    (void)proxy;
    AHSystemKeys *keys = (__bridge AHSystemKeys *)context;
    if (type != kCGEventKeyDown && type != kCGEventKeyUp) return event;
    if (!front(keys)) return event;
    int64_t key = CGEventGetIntegerValueField(event, kCGKeyboardEventKeycode);
    if (key < 0 || key >= 128) return event;
    if (type == kCGEventKeyUp) {
        bool wasHeld = keys->held[key];
        keys->held[key] = NO;
        return wasHeld ? NULL : event;
    }
    CGEventFlags flags = CGEventGetFlags(event);
    bool cmd = flags & kCGEventFlagMaskCommand;
    bool ctrl = flags & kCGEventFlagMaskControl;
    bool alt = flags & kCGEventFlagMaskAlternate;
    bool shift = flags & kCGEventFlagMaskShift;
    // Only a short allowlist, leaving typing, password fields and OS security shortcuts alone.
    bool allowed = (cmd && !ctrl && !alt &&
        (key == 48 || key == 50 || key == 49 || (key == 12 && !shift) ||
         (shift && (key == 20 || key == 21 || key == 23)))) ||
        (ctrl && !cmd && !alt && !shift && key >= 123 && key <= 126);
    if (!allowed) return event;
    if (!keys->forward(keys->receiver, (uint16_t)key, cmd, ctrl, alt, shift)) return event;
    keys->held[key] = YES;
    return NULL;
}

void *ah_shortcuts_start(void *view, const void *receiver, AHForwardKey forward) {
    if (![NSThread isMainThread] || !AXIsProcessTrusted()) return NULL;
    AHSystemKeys *keys = [AHSystemKeys new];
    keys->window = [(__bridge NSView *)view window];
    if (!front(keys)) return NULL;
    keys->receiver = receiver;
    keys->forward = forward;
    CGEventMask mask = CGEventMaskBit(kCGEventKeyDown) | CGEventMaskBit(kCGEventKeyUp);
    keys->tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap,
        kCGEventTapOptionDefault, mask, filter, (__bridge void *)keys);
    if (!keys->tap) return NULL;
    keys->source = CFMachPortCreateRunLoopSource(NULL, keys->tap, 0);
    if (!keys->source) return NULL;
    CFRunLoopAddSource(CFRunLoopGetMain(), keys->source, kCFRunLoopCommonModes);
    CGEventTapEnable(keys->tap, true);
    return (__bridge_retained void *)keys;
}

bool ah_shortcuts_active(void *handle) {
    AHSystemKeys *keys = (__bridge AHSystemKeys *)handle;
    return front(keys) && CGEventTapIsEnabled(keys->tap);
}

void ah_shortcuts_stop(void *handle) {
    AHSystemKeys *keys = (__bridge_transfer AHSystemKeys *)handle;
    CGEventTapEnable(keys->tap, false);
    CFMachPortInvalidate(keys->tap);
    CFRunLoopSourceInvalidate(keys->source);
}
