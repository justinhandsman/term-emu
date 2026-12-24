#import <AppKit/AppKit.h>
#import <Carbon/Carbon.h>
#import <IOSurface/IOSurface.h>
#import <QuartzCore/QuartzCore.h>
#import <bsm/libbsm.h>
#import <mach/mach.h>
#import <servers/bootstrap.h>

// The Mach protocol is documented in ABKit's docs/presentation.md.
enum { Hello = 1, Buffer = 2, Frame = 3, Gone = 4, Bye = 5, Released = 16, Tick = 17 };
typedef struct {
    mach_msg_header_t header;
    uint32_t words[2];
} SimpleMessage;
typedef struct {
    mach_msg_header_t header;
    mach_msg_body_t body;
    mach_msg_port_descriptor_t port;
    uint32_t words[4];
} ComplexMessage;
_Static_assert(offsetof(SimpleMessage, words) == 24, "Mach header layout");
_Static_assert(offsetof(ComplexMessage, words) == 40, "Mach descriptor layout");

// Matches surface.rs. Strings are borrowed until the synchronous callback returns.
enum { Mouse, Wheel, Key, Text, Focus, Edit };
enum { Move, Down, Up };
enum { Notch, Gesture, Stop };
typedef struct {
    uint32_t kind, detail, flags, button, clicks;
    double x, y, dx, dy;
    const char *key;
    size_t key_len;
    const char *code;
} NativeEvent;
typedef void (*EmitEvent)(const void *, uint32_t, const NativeEvent *);

@interface EmuABKitSurfaceView : NSView <NSTextInputClient>
@property (nonatomic) uint32_t pid;
@property (nonatomic) uint32_t block;
@property (nonatomic) const void *context;
@property (nonatomic) EmitEvent emit;
@property (nonatomic) NSSize cssSize;
@property (nonatomic, strong) NSMutableDictionary<NSNumber *, id> *buffers;
@property (nonatomic) uint32_t shownBuffer;
@property (nonatomic) NSUInteger pendingStops;
@property (nonatomic, strong) NSCursor *pageCursor;
- (BOOL)onScreen;
- (void)showBuffer:(uint32_t)buffer;
- (void)clearBuffers;
- (void)relinquishFocus;
@end

// The service, views, channel state and display link all run on AppKit's main thread.
static mach_port_t servicePort = MACH_PORT_NULL;
static dispatch_source_t machSource;
static NSMutableDictionary<NSNumber *, NSNumber *> *hostPorts;
static NSMutableDictionary<NSNumber *, NSMapTable<NSNumber *, EmuABKitSurfaceView *> *> *views;
static void updatePacer(void);

static void sendMach(uint32_t pid, mach_msg_id_t kind, uint32_t block, uint32_t buffer)
{
    mach_port_t port = [hostPorts[@(pid)] unsignedIntValue];
    if (!MACH_PORT_VALID(port))
        return;
    SimpleMessage message = {
        .header = {
            .msgh_bits = MACH_MSGH_BITS(MACH_MSG_TYPE_COPY_SEND, 0),
            .msgh_size = kind == Tick ? sizeof(mach_msg_header_t) : sizeof(SimpleMessage),
            .msgh_remote_port = port,
            .msgh_id = kind,
        },
        .words = { block, buffer },
    };
    kern_return_t result = mach_msg(&message.header, MACH_SEND_MSG | MACH_SEND_TIMEOUT,
        message.header.msgh_size, 0, MACH_PORT_NULL, kind == Tick ? 0 : 5, MACH_PORT_NULL);
    if (result == MACH_SEND_INVALID_DEST) {
        mach_port_deallocate(mach_task_self(), port);
        [hostPorts removeObjectForKey:@(pid)];
    }
}

@interface EmuABKitPacer : NSObject
- (void)tick:(id)link;
@end

@implementation EmuABKitPacer
- (void)tick:(id)link
{
    for (NSNumber *pid in views) {
        for (EmuABKitSurfaceView *view in views[pid].objectEnumerator) {
            if (view.onScreen) {
                sendMach(pid.unsignedIntValue, Tick, 0, 0);
                break;
            }
        }
    }
}
@end

static void updatePacer(void)
{
    // Older AppKit uses the host's built-in 60 Hz pacing.
    if (@available(macOS 14.0, *)) {
        static CADisplayLink *link;
        static __weak EmuABKitSurfaceView *source;
        EmuABKitSurfaceView *candidate = source;
        if (candidate.onScreen)
            return;
        for (NSNumber *pid in views) {
            for (EmuABKitSurfaceView *view in views[pid].objectEnumerator) {
                if (!view.onScreen)
                    continue;
                candidate = view;
                break;
            }
            if (candidate.onScreen)
                break;
        }
        [link invalidate];
        link = nil;
        source = nil;
        if (candidate.onScreen) {
            source = candidate;
            link = [candidate displayLinkWithTarget:[EmuABKitPacer new] selector:@selector(tick:)];
            [link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
        }
    }
}

static void handleMach(mach_msg_header_t *header, uint32_t pid)
{
    NSMapTable *hostViews = views[@(pid)];
    BOOL complex = (header->msgh_bits & MACH_MSGH_BITS_COMPLEX) != 0;
    if (!hostViews || MACH_PORT_VALID(header->msgh_remote_port) || MACH_PORT_VALID(header->msgh_voucher_port))
        goto discard;

    if (header->msgh_id == Hello || header->msgh_id == Buffer) {
        ComplexMessage *message = (ComplexMessage *)header;
        mach_msg_size_t expected = offsetof(ComplexMessage, words) + (header->msgh_id == Hello ? 8 : 16);
        if (!complex || header->msgh_size != expected || message->body.msgh_descriptor_count != 1
            || message->port.type != MACH_MSG_PORT_DESCRIPTOR || message->port.disposition != MACH_MSG_TYPE_PORT_SEND
            || !MACH_PORT_VALID(message->port.name))
            goto discard;
        if (header->msgh_id == Hello) {
            if (message->words[0] != 1 || message->words[1] != pid)
                goto discard;
            // A host sends hello only once for this service, even after its last tab closes.
            // Keep its live send right, but prune any old hosts left behind by a crash.
            for (NSNumber *other in hostPorts.allKeys) {
                mach_port_t port = hostPorts[other].unsignedIntValue;
                mach_port_type_t type;
                if (other.unsignedIntValue == pid || mach_port_type(mach_task_self(), port, &type) != KERN_SUCCESS
                    || !(type & MACH_PORT_TYPE_SEND)) {
                    mach_port_deallocate(mach_task_self(), port);
                    [hostPorts removeObjectForKey:other];
                }
            }
            hostPorts[@(pid)] = @(message->port.name);
            return;
        }
        EmuABKitSurfaceView *view = [hostViews objectForKey:@(message->words[0])];
        if (view && !view.pendingStops) {
            IOSurfaceRef surface = IOSurfaceLookupFromMachPort(message->port.name);
            if (surface)
                view.buffers[@(message->words[1])] = CFBridgingRelease(surface);
        }
        mach_port_deallocate(mach_task_self(), message->port.name);
        return;
    }

    if (complex)
        goto discard;
    SimpleMessage *message = (SimpleMessage *)header;
    switch (header->msgh_id) {
    case Frame:
    case Gone: {
        if (header->msgh_size != sizeof(SimpleMessage))
            goto discard;
        EmuABKitSurfaceView *view = [hostViews objectForKey:@(message->words[0])];
        if (!view || view.pendingStops)
            return;
        uint32_t buffer = message->words[1];
        if (header->msgh_id == Frame) {
            [view showBuffer:buffer];
        } else {
            if (view.shownBuffer == buffer) {
                view.layer.contents = nil;
                view.shownBuffer = 0;
                updatePacer();
            }
            [view.buffers removeObjectForKey:@(buffer)];
        }
        return;
    }
    case Bye: {
        if (header->msgh_size != sizeof(mach_msg_header_t) + sizeof(uint32_t))
            goto discard;
        EmuABKitSurfaceView *view = [hostViews objectForKey:@(message->words[0])];
        if (view.pendingStops)
            view.pendingStops--;
        [view clearBuffers];
        return;
    }
    default:
        break;
    }
discard:
    mach_msg_destroy(header);
}

const char *emu_abkit_service(kern_return_t *error)
{
    static char name[BOOTSTRAP_MAX_NAME_LEN];
    if (machSource)
        return name;
    snprintf(name, sizeof(name), "so.stencil.TermEmu.ABKit.%d", getpid());
    *error = bootstrap_check_in(bootstrap_port, name, &servicePort);
    if (*error != KERN_SUCCESS)
        return NULL;
    mach_port_limits_t limits = { .mpl_qlimit = MACH_PORT_QLIMIT_LARGE };
    mach_port_set_attributes(mach_task_self(), servicePort, MACH_PORT_LIMITS_INFO,
        (mach_port_info_t)&limits, MACH_PORT_LIMITS_INFO_COUNT);

    hostPorts = [NSMutableDictionary new];
    views = [NSMutableDictionary new];
    machSource = dispatch_source_create(DISPATCH_SOURCE_TYPE_MACH_RECV, servicePort, 0, dispatch_get_main_queue());
    dispatch_source_set_event_handler(machSource, ^{
        for (;;) {
            union {
                mach_msg_header_t header;
                uint8_t data[256];
            } message;
            mach_msg_option_t options = MACH_RCV_MSG | MACH_RCV_TIMEOUT
                | MACH_RCV_TRAILER_TYPE(MACH_MSG_TRAILER_FORMAT_0) | MACH_RCV_TRAILER_ELEMENTS(MACH_RCV_TRAILER_AUDIT);
            kern_return_t result = mach_msg(&message.header, options, 0, sizeof(message), servicePort, 0, MACH_PORT_NULL);
            if (result == MACH_RCV_TOO_LARGE)
                continue;
            if (result != MACH_MSG_SUCCESS)
                break;
            mach_msg_audit_trailer_t *trailer = (void *)(message.data + round_msg(message.header.msgh_size));
            @autoreleasepool {
                handleMach(&message.header, (uint32_t)audit_token_to_pid(trailer->msgh_audit));
            }
        }
    });
    dispatch_resume(machSource);
    return name;
}

static uint32_t modifiers(NSEvent *event)
{
    NSEventModifierFlags flags = event.modifierFlags;
    return ((flags & NSEventModifierFlagShift) ? 1 : 0)
        | ((flags & NSEventModifierFlagControl) ? 2 : 0)
        | ((flags & NSEventModifierFlagOption) ? 4 : 0)
        | ((flags & NSEventModifierFlagCommand) ? 8 : 0);
}

static const char *physicalCode(unsigned short keyCode)
{
    static const char *codes[128] = {
        [kVK_ANSI_A] = "KeyA", [kVK_ANSI_B] = "KeyB", [kVK_ANSI_C] = "KeyC", [kVK_ANSI_D] = "KeyD",
        [kVK_ANSI_E] = "KeyE", [kVK_ANSI_F] = "KeyF", [kVK_ANSI_G] = "KeyG", [kVK_ANSI_H] = "KeyH",
        [kVK_ANSI_I] = "KeyI", [kVK_ANSI_J] = "KeyJ", [kVK_ANSI_K] = "KeyK", [kVK_ANSI_L] = "KeyL",
        [kVK_ANSI_M] = "KeyM", [kVK_ANSI_N] = "KeyN", [kVK_ANSI_O] = "KeyO", [kVK_ANSI_P] = "KeyP",
        [kVK_ANSI_Q] = "KeyQ", [kVK_ANSI_R] = "KeyR", [kVK_ANSI_S] = "KeyS", [kVK_ANSI_T] = "KeyT",
        [kVK_ANSI_U] = "KeyU", [kVK_ANSI_V] = "KeyV", [kVK_ANSI_W] = "KeyW", [kVK_ANSI_X] = "KeyX",
        [kVK_ANSI_Y] = "KeyY", [kVK_ANSI_Z] = "KeyZ", [kVK_ANSI_0] = "Digit0", [kVK_ANSI_1] = "Digit1",
        [kVK_ANSI_2] = "Digit2", [kVK_ANSI_3] = "Digit3", [kVK_ANSI_4] = "Digit4", [kVK_ANSI_5] = "Digit5",
        [kVK_ANSI_6] = "Digit6", [kVK_ANSI_7] = "Digit7", [kVK_ANSI_8] = "Digit8", [kVK_ANSI_9] = "Digit9",
        [kVK_ANSI_Equal] = "Equal", [kVK_ANSI_Minus] = "Minus", [kVK_ANSI_RightBracket] = "BracketRight",
        [kVK_ANSI_LeftBracket] = "BracketLeft", [kVK_ANSI_Quote] = "Quote", [kVK_ANSI_Semicolon] = "Semicolon",
        [kVK_ANSI_Backslash] = "Backslash", [kVK_ANSI_Comma] = "Comma", [kVK_ANSI_Slash] = "Slash",
        [kVK_ANSI_Period] = "Period", [kVK_ANSI_Grave] = "Backquote", [kVK_Space] = "Space",
        [kVK_ISO_Section] = "IntlBackslash", [kVK_JIS_Yen] = "IntlYen", [kVK_JIS_Underscore] = "IntlRo",
        [kVK_RightShift] = "ShiftRight", [kVK_RightControl] = "ControlRight", [kVK_RightOption] = "AltRight",
        [kVK_RightCommand] = "MetaRight", [kVK_ANSI_KeypadEnter] = "NumpadEnter",
        [kVK_ANSI_Keypad0] = "Numpad0", [kVK_ANSI_Keypad1] = "Numpad1", [kVK_ANSI_Keypad2] = "Numpad2",
        [kVK_ANSI_Keypad3] = "Numpad3", [kVK_ANSI_Keypad4] = "Numpad4", [kVK_ANSI_Keypad5] = "Numpad5",
        [kVK_ANSI_Keypad6] = "Numpad6", [kVK_ANSI_Keypad7] = "Numpad7", [kVK_ANSI_Keypad8] = "Numpad8",
        [kVK_ANSI_Keypad9] = "Numpad9", [kVK_ANSI_KeypadDecimal] = "NumpadDecimal",
        [kVK_ANSI_KeypadMultiply] = "NumpadMultiply", [kVK_ANSI_KeypadPlus] = "NumpadAdd",
        [kVK_ANSI_KeypadDivide] = "NumpadDivide", [kVK_ANSI_KeypadMinus] = "NumpadSubtract",
        [kVK_ANSI_KeypadEquals] = "NumpadEqual",
    };
    return keyCode < sizeof(codes) / sizeof(codes[0]) ? codes[keyCode] : NULL;
}

static NSString *namedKey(NSEvent *event)
{
    switch (event.keyCode) {
    case kVK_Return: case kVK_ANSI_KeypadEnter: return @"Enter";
    case kVK_Tab: return @"Tab";
    case kVK_Delete: return @"Backspace";
    case kVK_ForwardDelete: return @"Delete";
    case kVK_Escape: return @"Escape";
    case kVK_LeftArrow: return @"ArrowLeft";
    case kVK_RightArrow: return @"ArrowRight";
    case kVK_UpArrow: return @"ArrowUp";
    case kVK_DownArrow: return @"ArrowDown";
    case kVK_Home: return @"Home";
    case kVK_End: return @"End";
    case kVK_PageUp: return @"PageUp";
    case kVK_PageDown: return @"PageDown";
    case kVK_Help: return @"Help";
    case kVK_ANSI_KeypadClear: return @"Clear";
    default: break;
    }
    NSString *characters = event.charactersIgnoringModifiers;
    if (characters.length == 1) {
        unichar character = [characters characterAtIndex:0];
        if (character >= NSF1FunctionKey && character <= NSF35FunctionKey)
            return [NSString stringWithFormat:@"F%u", character - NSF1FunctionKey + 1];
    }
    return nil;
}

static NSString *modalText(id string)
{
    return [string isKindOfClass:NSAttributedString.class] ? [string string] : string;
}

@implementation EmuABKitSurfaceView {
    NSTrackingArea *_pageTracking;
    NSMutableDictionary<NSNumber *, NSString *> *_pressedKeys;
    NSEvent *_interpreting;
    NSString *_markedText;
    NSRange _markedSelection;
    NSPoint _lastPointer;
    BOOL _pageFocused;
    NSPoint _lastPagePointer;
    uint8_t _pressedButtons;
    BOOL _scrolling;
}

- (instancetype)initWithFrame:(NSRect)frame
{
    self = [super initWithFrame:frame];
    if (self) {
        _buffers = [NSMutableDictionary new];
        _pressedKeys = [NSMutableDictionary new];
        _pageCursor = NSCursor.arrowCursor;
        _cssSize = NSMakeSize(1280, 800);
        self.wantsLayer = YES;
        self.layer.contentsGravity = kCAGravityResize;
        self.layer.masksToBounds = YES;
    }
    return self;
}

- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return self.block && !self.hidden; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }

- (BOOL)onScreen
{
    return self.shownBuffer && !self.hiddenOrHasHiddenAncestor && !NSIsEmptyRect(self.visibleRect)
        && (self.window.occlusionState & NSWindowOcclusionStateVisible);
}

- (void)showBuffer:(uint32_t)buffer
{
    id surface = self.buffers[@(buffer)];
    if (!surface) {
        sendMach(self.pid, Released, self.block, buffer);
        return;
    }
    uint32_t previous = self.shownBuffer;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    if (previous == buffer)
        self.layer.contents = nil;
    self.layer.contents = surface;
    [CATransaction commit];
    self.shownBuffer = buffer;
    if (previous && previous != buffer)
        sendMach(self.pid, Released, self.block, previous);
    if (!previous)
        updatePacer();
}

- (void)clearBuffers
{
    self.layer.contents = nil;
    self.shownBuffer = 0;
    [self.buffers removeAllObjects];
    updatePacer();
}

- (void)send:(NativeEvent)event
{
    if (self.emit && self.block)
        self.emit(self.context, self.block, &event);
}

- (void)send:(NativeEvent)event string:(NSString *)string
{
    if (!string.length)
        return;
    const char *bytes = string.UTF8String;
    if (!bytes)
        return;
    event.key = bytes;
    event.key_len = [string lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
    [self send:event];
}

- (void)setPageFocused:(BOOL)focused
{
    if (focused == _pageFocused)
        return;
    _pageFocused = focused;
    if (!focused) {
        for (NSNumber *keyCode in _pressedKeys) {
            [self send:(NativeEvent){ .kind = Key, .code = physicalCode(keyCode.unsignedShortValue) }
                 string:_pressedKeys[keyCode]];
        }
        [_pressedKeys removeAllObjects];
        [self.inputContext discardMarkedText];
        _markedText = nil;
    }
    [self send:(NativeEvent){ .kind = Focus, .detail = focused }];
}

- (BOOL)becomeFirstResponder
{
    [self setPageFocused:self.window.keyWindow];
    return YES;
}

- (BOOL)resignFirstResponder
{
    [self setPageFocused:NO];
    return YES;
}

- (void)relinquishFocus
{
    for (uint32_t button = 0; button < 3; button++) {
        if (_pressedButtons & (1 << button))
            [self send:(NativeEvent){ .kind = Mouse, .detail = Up, .button = button,
                .x = _lastPagePointer.x, .y = _lastPagePointer.y }];
    }
    _pressedButtons = 0;
    if (_scrolling) {
        [self send:(NativeEvent){ .kind = Wheel, .detail = Stop,
            .x = _lastPagePointer.x, .y = _lastPagePointer.y }];
        _scrolling = NO;
    }
    if (self.window.firstResponder == self)
        [self.window makeFirstResponder:self.superview];
    [self setPageFocused:NO];
}

- (void)windowFocusChanged:(NSNotification *)notification
{
    [self setPageFocused:self.window.keyWindow && self.window.firstResponder == self];
}

- (void)windowOcclusionChanged:(NSNotification *)notification
{
    updatePacer();
}

- (void)viewDidMoveToWindow
{
    [super viewDidMoveToWindow];
    NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
    [center removeObserver:self];
    if (self.window) {
        [center addObserver:self selector:@selector(windowFocusChanged:) name:NSWindowDidBecomeKeyNotification object:self.window];
        [center addObserver:self selector:@selector(windowFocusChanged:) name:NSWindowDidResignKeyNotification object:self.window];
        [center addObserver:self selector:@selector(windowOcclusionChanged:) name:NSWindowDidChangeOcclusionStateNotification object:self.window];
    }
    updatePacer();
}

- (void)updateTrackingAreas
{
    [super updateTrackingAreas];
    if (_pageTracking)
        [self removeTrackingArea:_pageTracking];
    _pageTracking = [[NSTrackingArea alloc] initWithRect:NSZeroRect
        options:NSTrackingInVisibleRect | NSTrackingActiveInKeyWindow | NSTrackingMouseEnteredAndExited | NSTrackingMouseMoved | NSTrackingCursorUpdate
        owner:self userInfo:nil];
    [self addTrackingArea:_pageTracking];
}

- (void)cursorUpdate:(NSEvent *)event { [self.pageCursor set]; }

- (NSPoint)pagePoint:(NSEvent *)event
{
    NSPoint point = [self convertPoint:event.locationInWindow fromView:nil];
    if (event.type == NSEventTypeLeftMouseDown || event.type == NSEventTypeRightMouseDown || event.type == NSEventTypeOtherMouseDown)
        _lastPointer = point;
    NSSize size = self.bounds.size;
    _lastPagePointer = size.width > 0 && size.height > 0
        ? NSMakePoint(point.x * self.cssSize.width / size.width, point.y * self.cssSize.height / size.height)
        : NSZeroPoint;
    return _lastPagePointer;
}

- (void)mouse:(NSEvent *)event action:(uint32_t)action button:(uint32_t)button
{
    if (self.hidden || !self.block)
        return;
    uint8_t mask = 1 << button;
    if (action == Down) {
        [self.window makeFirstResponder:self];
        _pressedButtons |= mask;
    } else if (action == Up) {
        if (!(_pressedButtons & mask))
            return;
        _pressedButtons &= ~mask;
    }
    NSPoint point = [self pagePoint:event];
    [self send:(NativeEvent){ .kind = Mouse, .detail = action, .flags = modifiers(event), .button = button,
        .clicks = action == Move ? 0 : (uint32_t)event.clickCount, .x = point.x, .y = point.y }];
}

- (void)mouseDown:(NSEvent *)e { [self mouse:e action:Down button:0]; }
- (void)mouseUp:(NSEvent *)e { [self mouse:e action:Up button:0]; }
- (void)mouseDragged:(NSEvent *)e { [self mouse:e action:Move button:0]; }
- (void)mouseEntered:(NSEvent *)e { [self mouse:e action:Move button:0]; }
- (void)mouseExited:(NSEvent *)e { [self mouse:e action:Move button:0]; }
- (void)mouseMoved:(NSEvent *)e { [self mouse:e action:Move button:0]; }
- (void)rightMouseDown:(NSEvent *)e { [self mouse:e action:Down button:1]; }
- (void)rightMouseUp:(NSEvent *)e { [self mouse:e action:Up button:1]; }
- (void)rightMouseDragged:(NSEvent *)e { [self mouse:e action:Move button:1]; }
- (void)otherMouseDown:(NSEvent *)e { if (e.buttonNumber == 2) [self mouse:e action:Down button:2]; }
- (void)otherMouseUp:(NSEvent *)e { if (e.buttonNumber == 2) [self mouse:e action:Up button:2]; }
- (void)otherMouseDragged:(NSEvent *)e { if (e.buttonNumber == 2) [self mouse:e action:Move button:2]; }

- (void)scrollWheel:(NSEvent *)event
{
    if (self.hidden || event.phase == NSEventPhaseMayBegin)
        return;
    NSPoint point = [self pagePoint:event];
    BOOL notch = !event.phase && !event.momentumPhase;
    BOOL ended = (event.phase | event.momentumPhase) & (NSEventPhaseEnded | NSEventPhaseCancelled);
    double unit = event.hasPreciseScrollingDeltas ? -1 : -40;
    double dx = event.scrollingDeltaX * unit;
    double dy = event.scrollingDeltaY * unit;
    NativeEvent step = { .kind = Wheel, .detail = notch ? Notch : Gesture, .flags = modifiers(event),
        .x = point.x, .y = point.y, .dx = dx, .dy = dy };
    if (dx || dy) {
        if (!notch)
            _scrolling = YES;
        [self send:step];
    }
    if (ended && _scrolling) {
        step.detail = Stop;
        step.dx = step.dy = 0;
        [self send:step];
        _scrolling = NO;
    }
}

- (void)sendKey:(NSString *)key event:(NSEvent *)event down:(BOOL)down
{
    if (down)
        _pressedKeys[@(event.keyCode)] = key;
    else
        [_pressedKeys removeObjectForKey:@(event.keyCode)];
    [self send:(NativeEvent){ .kind = Key, .detail = down, .flags = modifiers(event), .code = physicalCode(event.keyCode) }
         string:key];
}

- (void)forwardKeyDown:(NSEvent *)event
{
    NSString *key = namedKey(event);
    if (key) {
        [self sendKey:key event:event down:YES];
        return;
    }
    BOOL shortcut = (event.modifierFlags & (NSEventModifierFlagControl | NSEventModifierFlagCommand)) != 0;
    NSString *text = shortcut ? event.charactersIgnoringModifiers : event.characters;
    if (text.length == 1 && [text characterAtIndex:0] >= 0x20 && [text characterAtIndex:0] <= 0x7e)
        [self sendKey:text event:event down:YES];
    else if (!shortcut)
        [self send:(NativeEvent){ .kind = Text } string:text];
}

- (void)keyDown:(NSEvent *)event
{
    if (!(event.modifierFlags & (NSEventModifierFlagControl | NSEventModifierFlagCommand))) {
        _interpreting = event;
        BOOL handled = [self.inputContext handleEvent:event];
        _interpreting = nil;
        if (handled)
            return;
    }
    [self forwardKeyDown:event];
}

- (void)keyUp:(NSEvent *)event
{
    NSString *key = _pressedKeys[@(event.keyCode)];
    if (key)
        [self sendKey:key event:event down:NO];
}

- (void)flagsChanged:(NSEvent *)event
{
    NSString *key;
    NSEventModifierFlags flag;
    switch (event.keyCode) {
    case kVK_Shift: case kVK_RightShift: key = @"Shift"; flag = NSEventModifierFlagShift; break;
    case kVK_Control: case kVK_RightControl: key = @"Control"; flag = NSEventModifierFlagControl; break;
    case kVK_Option: case kVK_RightOption: key = @"Alt"; flag = NSEventModifierFlagOption; break;
    case kVK_Command: case kVK_RightCommand: key = @"Meta"; flag = NSEventModifierFlagCommand; break;
    case kVK_CapsLock: key = @"CapsLock"; flag = NSEventModifierFlagCapsLock; break;
    default: return;
    }
    BOOL down = (event.modifierFlags & flag) && !_pressedKeys[@(event.keyCode)];
    [self sendKey:key event:event down:down];
}

- (void)insertText:(id)string replacementRange:(NSRange)range
{
    NSString *text = modalText(string);
    BOOL composing = self.hasMarkedText;
    _markedText = nil;
    // Preserve real key events for ordinary typing; composed text has no equivalent key.
    if (!composing && _interpreting && text.length == 1 && [text characterAtIndex:0] <= 0x7e
        && [text isEqualToString:_interpreting.characters]) {
        [self forwardKeyDown:_interpreting];
    } else {
        [self send:(NativeEvent){ .kind = Text } string:text];
    }
}

- (void)doCommandBySelector:(SEL)selector
{
    if (_interpreting)
        [self forwardKeyDown:_interpreting];
}

- (void)setMarkedText:(id)string selectedRange:(NSRange)selection replacementRange:(NSRange)replacement
{
    _markedText = [modalText(string) copy];
    _markedSelection = selection;
}

- (void)unmarkText { _markedText = nil; }
- (BOOL)hasMarkedText { return _markedText.length > 0; }
- (NSRange)markedRange { return self.hasMarkedText ? NSMakeRange(0, _markedText.length) : NSMakeRange(NSNotFound, 0); }
- (NSRange)selectedRange { return self.hasMarkedText ? _markedSelection : NSMakeRange(NSNotFound, 0); }
- (NSArray<NSAttributedStringKey> *)validAttributesForMarkedText { return @[]; }
- (NSUInteger)characterIndexForPoint:(NSPoint)point { return NSNotFound; }

- (NSAttributedString *)attributedSubstringForProposedRange:(NSRange)range actualRange:(NSRangePointer)actual
{
    if (!self.hasMarkedText || range.location == NSNotFound)
        return nil;
    NSRange intersection = NSIntersectionRange(range, self.markedRange);
    if (!intersection.length)
        return nil;
    if (actual)
        *actual = intersection;
    return [[NSAttributedString alloc] initWithString:[_markedText substringWithRange:intersection]];
}

- (NSRect)firstRectForCharacterRange:(NSRange)range actualRange:(NSRangePointer)actual
{
    if (actual)
        *actual = self.markedRange;
    // The remote view draws the caret; place the candidate panel near the last local click.
    NSRect local = NSMakeRect(_lastPointer.x, _lastPointer.y, 1, 16);
    return [self.window convertRectToScreen:[self convertRect:local toView:nil]];
}

- (void)copy:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"copy"]; }
- (void)cut:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"cut"]; }
- (void)paste:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"paste"]; }
- (void)selectAll:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"selectAll"]; }
- (void)undo:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"undo"]; }
- (void)redo:(id)sender { [self send:(NativeEvent){ .kind = Edit } string:@"redo"]; }
- (void)pasteAsPlainText:(id)sender
{
    [self send:(NativeEvent){ .kind = Text } string:[NSPasteboard.generalPasteboard stringForType:NSPasteboardTypeString]];
}
@end

static double backingScale(EmuABKitSurfaceView *view)
{
    double scale = view.window ? view.window.backingScaleFactor : 1;
    if (view.layer.contentsScale != scale)
        view.layer.contentsScale = scale;
    return scale;
}

void *emu_abkit_surface_attach(void *parent, uint32_t pid, const void *context, EmitEvent emit, double *scale)
{
    EmuABKitSurfaceView *view = [[EmuABKitSurfaceView alloc] initWithFrame:NSZeroRect];
    view.pid = pid;
    view.context = context;
    view.emit = emit;
    view.hidden = YES;
    [(__bridge NSView *)parent addSubview:view];
    *scale = backingScale(view);
    return (__bridge_retained void *)view;
}

void emu_abkit_surface_bind(void *handle, uint32_t block)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    NSNumber *pid = @(view.pid);
    NSMapTable *hostViews = views[pid];
    if (!hostViews) {
        hostViews = [NSMapTable strongToWeakObjectsMapTable];
        views[pid] = hostViews;
    }
    view.block = block;
    [hostViews setObject:view forKey:@(block)];
}

double emu_abkit_surface_frame(void *handle, void *parentHandle, double x, double y, double width, double height)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    NSView *parent = (__bridge NSView *)parentHandle;
    if (view.superview != parent) {
        [view relinquishFocus];
        [view removeFromSuperview];
        [parent addSubview:view];
    }
    NSRect bounds = parent.bounds;
    NSRect frame = NSMakeRect(NSMinX(bounds) + x,
        parent.isFlipped ? NSMinY(bounds) + y : NSMaxY(bounds) - y - height, width, height);
    if (!NSEqualRects(view.frame, frame)) {
        view.frame = frame;
        updatePacer();
    }
    return backingScale(view);
}

void emu_abkit_surface_css_size(void *handle, uint32_t width, uint32_t height)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    view.cssSize = NSMakeSize(width, height);
}

void emu_abkit_surface_visible(void *handle, bool visible)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    view.hidden = !visible;
    if (!visible)
        [view relinquishFocus];
    updatePacer();
}

void emu_abkit_surface_stopping(void *handle)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    // Ignore queued frames until each stop is acknowledged on the Mach channel.
    // A new presentation can reuse the old presentation's buffer IDs.
    view.pendingStops++;
    [view clearBuffers];
}

void emu_abkit_surface_cursor(void *handle, const char *bytes, size_t len)
{
    EmuABKitSurfaceView *view = (__bridge EmuABKitSurfaceView *)handle;
    NSString *name = [[NSString alloc] initWithBytes:bytes length:len encoding:NSUTF8StringEncoding];
    static NSDictionary<NSString *, NSCursor *> *cursors;
    if (!cursors) {
        cursors = @{
            @"pointer": NSCursor.pointingHandCursor, @"text": NSCursor.IBeamCursor,
            @"vertical-text": NSCursor.IBeamCursorForVerticalLayout, @"crosshair": NSCursor.crosshairCursor,
            @"grab": NSCursor.openHandCursor, @"grabbing": NSCursor.closedHandCursor,
            @"not-allowed": NSCursor.operationNotAllowedCursor, @"no-drop": NSCursor.operationNotAllowedCursor,
            @"context-menu": NSCursor.contextualMenuCursor, @"copy": NSCursor.dragCopyCursor,
            @"alias": NSCursor.dragLinkCursor, @"ew-resize": NSCursor.resizeLeftRightCursor,
            @"col-resize": NSCursor.resizeLeftRightCursor, @"ns-resize": NSCursor.resizeUpDownCursor,
            @"row-resize": NSCursor.resizeUpDownCursor, @"e-resize": NSCursor.resizeRightCursor,
            @"w-resize": NSCursor.resizeLeftCursor, @"n-resize": NSCursor.resizeUpCursor,
            @"s-resize": NSCursor.resizeDownCursor,
        };
    }
    NSCursor *cursor = (name ? cursors[name] : nil) ?: NSCursor.arrowCursor;
    if (view.pageCursor == cursor)
        return;
    view.pageCursor = cursor;
    if (!view.hidden && view.window.keyWindow) {
        NSPoint local = [view convertPoint:view.window.mouseLocationOutsideOfEventStream fromView:nil];
        if (NSPointInRect(local, view.visibleRect))
            [cursor set];
    }
}

void emu_abkit_surface_detach(void *handle)
{
    EmuABKitSurfaceView *view = (__bridge_transfer EmuABKitSurfaceView *)handle;
    NSNumber *pid = @(view.pid);
    NSMapTable *hostViews = views[pid];
    [hostViews removeObjectForKey:@(view.block)];
    if (!hostViews.count)
        [views removeObjectForKey:pid];
    view.emit = NULL;
    view.context = NULL;
    [view removeFromSuperview];
    [view clearBuffers];
}
