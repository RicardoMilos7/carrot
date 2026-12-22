// The Radish iOS host is native UIKit. Carrot owns layout, the application and
// the RGBA frame; UIKit owns the scene, first responder and assistive elements.
#import <CoreFoundation/CoreFoundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>
#import <TargetConditionals.h>
#import <UIKit/UIKit.h>

#include "../radish_mobile.h"
#include "frame_checks.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum {
    RDDown = RADISH_MOBILE_DOWN, RDUp = RADISH_MOBILE_UP, RDWheel = RADISH_MOBILE_SCROLL,
    RDKeyDown = RADISH_MOBILE_KEY_DOWN, RDKeyUp = RADISH_MOBILE_KEY_UP,
    RDText = RADISH_MOBILE_TEXT, RDPreedit = RADISH_MOBILE_PREEDIT, RDDrag = RADISH_MOBILE_DRAG,
    RDContext = RADISH_MOBILE_CONTEXT_MENU,
    RDFocus = RADISH_MOBILE_ACCESS_FOCUS, RDActivate = RADISH_MOBILE_ACCESS_ACTIVATE,
    RDNumber = RADISH_MOBILE_ACCESS_NUMBER, RDForeground = RADISH_MOBILE_FOREGROUND,
    RDBack = RADISH_MOBILE_BACK, RDRedraw = RADISH_MOBILE_INVALIDATE,
    RDSelect = RADISH_MOBILE_SELECT, RDReplace = RADISH_MOBILE_REPLACE,
    RDScroll = RADISH_MOBILE_ACCESS_SCROLL, RDCancelPointer = RADISH_MOBILE_CANCEL_POINTER,
};

static NSString *Text(id value) {
    return [value isKindOfClass:NSString.class] ? value : @"";
}

static NSNumber *Number(id value) {
    return [value isKindOfClass:NSNumber.class] && isfinite([value doubleValue]) ? value : nil;
}

static BOOL Yes(NSDictionary *record, NSString *key) {
    return [Number(record[key]) boolValue];
}

static CGRect NodeFrame(NSDictionary *node) {
    NSNumber *x = Number(node[@"x"]), *y = Number(node[@"y"]);
    NSNumber *width = Number(node[@"width"]), *height = Number(node[@"height"]);
    if (!x || !y || !width || !height || width.doubleValue <= 0 || height.doubleValue <= 0) {
        return CGRectZero;
    }
    return CGRectMake(x.doubleValue, y.doubleValue, width.doubleValue, height.doubleValue);
}

@interface RadishMetalView : UIView
@end
@implementation RadishMetalView
+ (Class)layerClass { return CAMetalLayer.class; }
@end

// Round-robin staging textures are reused only after their command completes.
// When every slot is busy, skip the frame rather than waiting to reuse storage.
@interface RadishUpload : NSObject
@property(nonatomic, strong) id<MTLTexture> texture;
@property(nonatomic, readonly) dispatch_semaphore_t idle;
@end
@implementation RadishUpload
- (instancetype)init {
    if ((self = [super init])) _idle = dispatch_semaphore_create(1);
    return self;
}
@end

typedef NS_ENUM(NSInteger, RadishPresentation) {
    RadishPresentationQueued, RadishPresentationRetry, RadishPresentationFailed,
};

@interface RadishMetalPresenter : NSObject
@property(nonatomic, strong, readonly) RadishMetalView *view;
@property(nonatomic, copy) void (^ready)(void);
@property(nonatomic, copy) void (^failed)(void);
- (instancetype)init;
- (void)resize:(CGRect)bounds scale:(CGFloat)scale;
- (RadishPresentation)present:(RadishMobileFrame)frame;
@end

@implementation RadishMetalPresenter {
    id<MTLDevice> _device;
    id<MTLCommandQueue> _queue;
    id<MTLRenderPipelineState> _pipeline;
    NSArray<RadishUpload *> *_uploads;
    NSUInteger _next;
    BOOL _readyOnce;
}
- (instancetype)init {
    if (!(self = [super init])) return nil;
    _device = MTLCreateSystemDefaultDevice();
    _queue = [_device newCommandQueue];
    if (!_queue) return nil;

    // Sampling an RGBA upload instead of blitting permits Apple's opaque BGRA
    // framebuffer format and scales the runtime's DPR-capped frames correctly.
    NSString *source =
        @"#include <metal_stdlib>\n"
         "using namespace metal;\n"
         "struct V { float4 position [[position]]; float2 uv; };\n"
         "vertex V radish_vertex(uint id [[vertex_id]]) {\n"
         "  float2 uv = float2((id << 1) & 2u, id & 2u);\n"
         "  return V{float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0), uv};\n"
         "}\n"
         "fragment float4 radish_pixels(V in [[stage_in]], texture2d<float> image [[texture(0)]]) {\n"
         "  constexpr sampler s(coord::normalized, address::clamp_to_edge, filter::linear);\n"
         "  float4 rgba = image.sample(s, in.uv);\n"
         "  return float4(mix(float3(1), rgba.rgb, rgba.a), 1);\n"
         "}\n";
    NSError *error = nil;
    id<MTLLibrary> library = [_device newLibraryWithSource:source options:nil error:&error];
    if (!library) {
        NSLog(@"Radish could not initialize Metal shaders: %@", error.localizedDescription);
        return nil;
    }
    MTLRenderPipelineDescriptor *pipeline = [MTLRenderPipelineDescriptor new];
    pipeline.vertexFunction = [library newFunctionWithName:@"radish_vertex"];
    pipeline.fragmentFunction = [library newFunctionWithName:@"radish_pixels"];
    pipeline.colorAttachments[0].pixelFormat = MTLPixelFormatBGRA8Unorm;
    _pipeline = [_device newRenderPipelineStateWithDescriptor:pipeline error:&error];
    if (!_pipeline) {
        NSLog(@"Radish could not initialize the Metal render pipeline: %@", error.localizedDescription);
        return nil;
    }

    _uploads = @[[RadishUpload new], [RadishUpload new], [RadishUpload new]];
    _view = [RadishMetalView new];
    _view.userInteractionEnabled = NO;
    CAMetalLayer *layer = (CAMetalLayer *)_view.layer;
    layer.device = _device;
    layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
    layer.framebufferOnly = YES;
    layer.opaque = YES;
    layer.maximumDrawableCount = 3;
    CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    layer.colorspace = colorSpace;
    if (colorSpace) CGColorSpaceRelease(colorSpace);
    return self;
}
- (void)resize:(CGRect)bounds scale:(CGFloat)scale {
    _view.frame = bounds;
    _view.contentScaleFactor = scale;
    ((CAMetalLayer *)_view.layer).drawableSize =
        CGSizeMake(ceil(bounds.size.width * scale), ceil(bounds.size.height * scale));
}
- (void)reportFrameReady {
    // Both Metal callbacks marshal here, never touching UI state on Metal's thread.
    if (_readyOnce) return;
    _readyOnce = YES;
    if (self.ready) self.ready();
}
- (RadishPresentation)present:(RadishMobileFrame)frame {
    RadishUpload *upload = nil;
    for (NSUInteger i = 0; i < _uploads.count; ++i) {
        RadishUpload *candidate = _uploads[_next];
        _next = (_next + 1) % _uploads.count;
        if (dispatch_semaphore_wait(candidate.idle, DISPATCH_TIME_NOW) == 0) {
            upload = candidate;
            break;
        }
    }
    if (!upload) return RadishPresentationRetry;
    if (upload.texture.width != frame.width || upload.texture.height != frame.height) {
        MTLTextureDescriptor *texture = [MTLTextureDescriptor
            texture2DDescriptorWithPixelFormat:MTLPixelFormatRGBA8Unorm
            width:frame.width height:frame.height mipmapped:NO];
        texture.storageMode = MTLStorageModeShared;
        texture.usage = MTLTextureUsageShaderRead;
        upload.texture = [_device newTextureWithDescriptor:texture];
    }
    if (!upload.texture) {
        dispatch_semaphore_signal(upload.idle);
        return RadishPresentationFailed;
    }
    // Metal takes the bytes synchronously here. No bridge-owned pointer
    // escapes this method or reaches the command-buffer callback.
    [upload.texture replaceRegion:MTLRegionMake2D(0, 0, frame.width, frame.height)
                    mipmapLevel:0 withBytes:frame.rgba bytesPerRow:frame.stride];
    id<CAMetalDrawable> drawable = [(CAMetalLayer *)_view.layer nextDrawable];
    if (!drawable) {
        dispatch_semaphore_signal(upload.idle);
        return RadishPresentationRetry;
    }
    id<MTLCommandBuffer> command = [_queue commandBuffer];
    MTLRenderPassDescriptor *pass = [MTLRenderPassDescriptor renderPassDescriptor];
    pass.colorAttachments[0].texture = drawable.texture;
    pass.colorAttachments[0].loadAction = MTLLoadActionDontCare;
    pass.colorAttachments[0].storeAction = MTLStoreActionStore;
    id<MTLRenderCommandEncoder> encoder = [command renderCommandEncoderWithDescriptor:pass];
    if (!encoder) {
        dispatch_semaphore_signal(upload.idle);
        return RadishPresentationFailed;
    }
    [encoder setRenderPipelineState:_pipeline];
    [encoder setFragmentTexture:upload.texture atIndex:0];
    [encoder drawPrimitives:MTLPrimitiveTypeTriangle vertexStart:0 vertexCount:3];
    [encoder endEncoding];

    __weak RadishMetalPresenter *weakSelf = self;
    const BOOL awaitingReady = !_readyOnce;
#if !TARGET_OS_SIMULATOR
    if (awaitingReady) {
        [drawable addPresentedHandler:^(id<MTLDrawable> displayed) {
            if (displayed.presentedTime > 0) {
                dispatch_async(dispatch_get_main_queue(), ^{ [weakSelf reportFrameReady]; });
            }
        }];
    }
#endif
    [command addCompletedHandler:^(id<MTLCommandBuffer> completed) {
        dispatch_semaphore_signal(upload.idle);
        if (completed.status == MTLCommandBufferStatusError) {
            dispatch_async(dispatch_get_main_queue(), ^{
                RadishMetalPresenter *owner = weakSelf;
                if (owner.failed) owner.failed();
            });
        }
#if TARGET_OS_SIMULATOR
        // The Simulator SDK has no drawable-presented callback. The command
        // must still render successfully; the smoke test captures the screen
        // separately. Device builds instead wait for actual presentation.
        else if (awaitingReady && completed.status == MTLCommandBufferStatusCompleted) {
            dispatch_async(dispatch_get_main_queue(), ^{ [weakSelf reportFrameReady]; });
        }
#endif
    }];
    [command presentDrawable:drawable];
    [command commit];
    return RadishPresentationQueued;
}
@end

static BOOL PresentSoftware(CALayer *layer, RadishMobileFrame frame) {
    // Core Animation may retain data past the next bridge call, so the software
    // path must copy. Specify the RGBA byte order and straight alpha explicitly.
    NSData *bytes = [NSData dataWithBytes:frame.rgba length:(size_t)frame.stride * frame.height];
    CGDataProviderRef provider = CGDataProviderCreateWithCFData((__bridge CFDataRef)bytes);
    CGColorSpaceRef colorSpace = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGImageRef image = provider && colorSpace ? CGImageCreate(
        frame.width, frame.height, 8, 32, frame.stride, colorSpace,
        kCGBitmapByteOrder32Big | kCGImageAlphaLast, provider, NULL, false,
        kCGRenderingIntentDefault) : NULL;
    if (image) {
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        layer.contents = (__bridge id)image;
        [CATransaction commit];
        CGImageRelease(image);
    }
    if (colorSpace) CGColorSpaceRelease(colorSpace);
    if (provider) CGDataProviderRelease(provider);
    return image != NULL;
}

// UIView subclasses intercept only touch hit-testing; the real UIKit text
// inputs retain keyboard, selection, text services, and accessibility behavior.
@interface RadishTextField : UITextField
@property(nonatomic, copy) void (^emptyDelete)(void);
@end
@implementation RadishTextField
- (void)deleteBackward {
    if (!self.text.length && self.emptyDelete) self.emptyDelete();
    else [super deleteBackward];
}
- (BOOL)pointInside:(CGPoint)point withEvent:(UIEvent *)event {
    (void)point; (void)event;
    return NO;
}
@end
@interface RadishTextArea : UITextView
@property(nonatomic, copy) void (^emptyDelete)(void);
@end
@implementation RadishTextArea
- (void)deleteBackward {
    if (!self.text.length && self.emptyDelete) self.emptyDelete();
    else [super deleteBackward];
}
- (BOOL)pointInside:(CGPoint)point withEvent:(UIEvent *)event {
    (void)point; (void)event;
    return NO;
}
@end

@class RadishView;
@interface RadishAccessElement : UIAccessibilityElement
@property(nonatomic, weak) RadishView *owner;
@property(nonatomic) int32_t nodeID;
@end

@interface RadishView : UIView <UITextFieldDelegate, UITextViewDelegate>
- (void)activate;
- (void)deactivate;
- (void)stop;
- (void)endEditor;
- (void)flushEditor;
- (void)readAccessibility;
- (BOOL)accessActivate:(int32_t)nodeID;
- (void)accessFocus:(int32_t)nodeID;
- (void)accessAdjust:(int32_t)nodeID direction:(NSInteger)direction;
- (BOOL)accessScroll:(int32_t)nodeID direction:(UIAccessibilityScrollDirection)direction;
@end

@implementation RadishAccessElement
- (BOOL)accessibilityActivate { return [self.owner accessActivate:self.nodeID]; }
- (BOOL)accessibilityPerformEscape { return [self.owner accessibilityPerformEscape]; }
- (void)accessibilityElementDidBecomeFocused { [self.owner accessFocus:self.nodeID]; }
- (void)accessibilityIncrement { [self.owner accessAdjust:self.nodeID direction:1]; }
- (void)accessibilityDecrement { [self.owner accessAdjust:self.nodeID direction:-1]; }
- (BOOL)accessibilityScroll:(UIAccessibilityScrollDirection)direction {
    return [self.owner accessScroll:self.nodeID direction:direction];
}
@end

typedef UIView<UITextInput> RadishEditor;

static NSString *EditorText(RadishEditor *editor) {
    if ([editor isKindOfClass:UITextField.class]) return ((UITextField *)editor).text ?: @"";
    return ((UITextView *)editor).text ?: @"";
}

static void SetEditorText(RadishEditor *editor, NSString *text) {
    if ([editor isKindOfClass:UITextField.class]) ((UITextField *)editor).text = text;
    else ((UITextView *)editor).text = text;
}

static NSInteger RadishUTF8ByteOffset(NSString *text, NSInteger utf16) {
    if (utf16 < 0 || (NSUInteger)utf16 > text.length) return -1;
    // UITextInput does not ordinarily put a caret inside a surrogate pair;
    // reject such an offset instead of retargeting the replacement.
    if (utf16 > 0 && (NSUInteger)utf16 < text.length
        && CFStringIsSurrogateHighCharacter([text characterAtIndex:(NSUInteger)utf16 - 1])
        && CFStringIsSurrogateLowCharacter([text characterAtIndex:(NSUInteger)utf16])) return -1;
    return (NSInteger)[[text substringToIndex:(NSUInteger)utf16] lengthOfBytesUsingEncoding:NSUTF8StringEncoding];
}

static NSInteger PositionForByte(NSData *bytes, NSInteger offset) {
    if (offset < 0 || (NSUInteger)offset > bytes.length) return -1;
    if (offset == 0) return 0;
    NSString *prefix = [[NSString alloc] initWithBytes:bytes.bytes length:(NSUInteger)offset
                                            encoding:NSUTF8StringEncoding];
    return prefix ? (NSInteger)prefix.length : -1;
}

// Smallest common prefix/suffix at complete UTF-16 scalar boundaries. UIKit
// can replace a selection or an autocorrected range, not just append a key.
static NSRange Difference(NSString *previous, NSString *present, NSRange *replacement) {
    NSUInteger start = 0, oldEnd = previous.length, newEnd = present.length;
    NSUInteger limit = MIN(oldEnd, newEnd);
    while (start < limit && [previous characterAtIndex:start] == [present characterAtIndex:start]) ++start;
    if (start && start < oldEnd && CFStringIsSurrogateLowCharacter([previous characterAtIndex:start])) --start;
    while (oldEnd > start && newEnd > start
           && [previous characterAtIndex:oldEnd - 1] == [present characterAtIndex:newEnd - 1]) {
        --oldEnd;
        --newEnd;
    }
    if (oldEnd < previous.length && CFStringIsSurrogateLowCharacter([previous characterAtIndex:oldEnd])) {
        ++oldEnd;
        ++newEnd;
    }
    *replacement = NSMakeRange(start, newEnd - start);
    return NSMakeRange(start, oldEnd - start);
}

@implementation RadishView {
    CADisplayLink *_clock;
    CFTimeInterval _previousFrame;
    BOOL _active, _started, _fatal, _requiresMetal, _softwareAdvertised;
    RadishMetalPresenter *_metal;
    CGSize _size;
    CGFloat _scale, _keyboard;
    UIEdgeInsets _safe;
    UILabel *_error;
    UITouch *_touch;
    CGPoint _touchStart, _touchLast;
    BOOL _panning, _scroller, _directDrag, _contextOpened;
    UILongPressGestureRecognizer *_longPress;

    NSData *_accessBytes;
    NSDictionary<NSNumber *, NSDictionary *> *_nodes;
    NSDictionary<NSNumber *, RadishAccessElement *> *_elements;
    NSArray<RadishAccessElement *> *_ordered;
    NSDictionary *_editorState;
    RadishTextField *_field, *_secureField;
    RadishTextArea *_area;
    RadishEditor *_editor;
    int32_t _editorID;
    NSString *_committed;
    BOOL _keyboardAllowed, _editingSecure, _editingScratch, _composing, _syncEditor, _editQueued, _editorDirty;
}

- (instancetype)initWithFrame:(CGRect)frame {
    if (!(self = [super initWithFrame:frame])) return nil;
    self.backgroundColor = UIColor.whiteColor;
    self.isAccessibilityElement = NO;
    self.multipleTouchEnabled = YES;
    self.layer.contentsGravity = kCAGravityResize;
    self.layer.masksToBounds = YES;

    NSString *renderer = Text([NSBundle.mainBundle objectForInfoDictionaryKey:@"RadishRendererMode"]);
    _requiresMetal = [renderer isEqualToString:@"gpu"];
    if (![renderer isEqualToString:@"software"]) {
        _metal = [RadishMetalPresenter new];
        if (_metal) {
            __weak RadishView *weakSelf = self;
            _metal.ready = ^{ [weakSelf reportReady:@"Metal"]; };
            _metal.failed = ^{ [weakSelf metalFailed]; };
            [self addSubview:_metal.view];
        } else if (_requiresMetal) {
            [self fail:@"Metal is required for this app, but could not be initialized."];
        }
    }

    _field = [RadishTextField new];
    _secureField = [RadishTextField new];
    _secureField.secureTextEntry = YES;
    _secureField.autocorrectionType = UITextAutocorrectionTypeNo;
    _secureField.spellCheckingType = UITextSpellCheckingTypeNo;
    _area = [RadishTextArea new];
    for (UITextField *field in @[_field, _secureField]) {
        field.delegate = self;
        field.textColor = UIColor.clearColor;
        field.backgroundColor = UIColor.clearColor;
        field.autocapitalizationType = UITextAutocapitalizationTypeNone;
        [field addTarget:self action:@selector(editorControlChanged:) forControlEvents:UIControlEventEditingChanged];
    }
    __weak RadishView *weakSelf = self;
    void (^emptyDelete)(void) = ^{
        RadishView *owner = weakSelf;
        if (owner && owner->_editingScratch) {
            [owner send:RDKeyDown x:0 y:0 a:0 b:0 text:@"Backspace"];
            [owner send:RDKeyUp x:0 y:0 a:0 b:0 text:@"Backspace"];
        }
    };
    _field.emptyDelete = emptyDelete;
    _secureField.emptyDelete = emptyDelete;
    _area.emptyDelete = emptyDelete;
    _area.delegate = self;
    _area.textColor = UIColor.clearColor;
    _area.backgroundColor = UIColor.clearColor;
    _area.autocapitalizationType = UITextAutocapitalizationTypeNone;
    for (UIView *editor in @[_field, _secureField, _area]) {
        editor.tintColor = UIColor.clearColor;
        editor.hidden = YES;
        editor.isAccessibilityElement = NO;
        [self addSubview:editor];
    }

    _longPress = [[UILongPressGestureRecognizer alloc] initWithTarget:self action:@selector(longPressed:)];
    _longPress.cancelsTouchesInView = NO;
    _longPress.delaysTouchesBegan = NO;
    [self addGestureRecognizer:_longPress];
    return self;
}

- (void)reportReady:(NSString *)renderer {
    if (_fatal || !getenv("RADISH_MOBILE_SMOKE")) return;
    fprintf(stderr, "Radish mobile ready (%s)\n", renderer.UTF8String);
    fflush(stderr);
}

- (void)fail:(NSString *)message {
    if (_fatal) return;
    _fatal = YES;
    NSLog(@"Radish: %@", message);
    [self stop];
    _error = [[UILabel alloc] initWithFrame:CGRectInset(self.bounds, 24, 24)];
    _error.autoresizingMask = UIViewAutoresizingFlexibleWidth | UIViewAutoresizingFlexibleHeight;
    _error.backgroundColor = UIColor.systemBackgroundColor;
    _error.textColor = UIColor.labelColor;
    _error.textAlignment = NSTextAlignmentCenter;
    _error.numberOfLines = 0;
    _error.text = message;
    [self addSubview:_error];
    self.accessibilityElements = @[_error];
}

- (int32_t)send:(int32_t)kind x:(double)x y:(double)y a:(int32_t)a b:(int32_t)b text:(NSString *)text {
    if (!_started) return 0;
    NSData *utf8 = text ? [text dataUsingEncoding:NSUTF8StringEncoding] : nil;
    if (text && (!utf8 || utf8.length > 65536)) return -2;
    return radish_mobile_event(kind, x, y, a, b, utf8.bytes, utf8.length);
}

- (int32_t)simple:(int32_t)kind a:(int32_t)a {
    return [self send:kind x:0 y:0 a:a b:0 text:nil];
}

- (void)activate {
    if (_active || _fatal) return;
    _active = YES;
    _previousFrame = 0;
    if (_started) [self simple:RDForeground a:1];
    if (!_editor) [self becomeFirstResponder];
    _clock = [CADisplayLink displayLinkWithTarget:self selector:@selector(frame:)];
    [_clock addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
}

- (void)deactivate {
    [_clock invalidate];
    _clock = nil;
    _previousFrame = 0;
    if (!_active) return;
    _active = NO;
    if (_editor) [self flushEditor];
    [self simple:RDCancelPointer a:0];
    _touch = nil;
    _keyboardAllowed = NO;
    [self endEditor];
    [self simple:RDForeground a:0];
}

- (void)stop {
    [self deactivate];
    if (_started) {
        _started = NO;
        radish_mobile_stop();
    }
    _accessBytes = nil;
    _nodes = nil;
    _ordered = nil;
    _elements = nil;
    _editorState = nil;
    self.accessibilityElements = nil;
    self.layer.contents = nil;
}

- (BOOL)canBecomeFirstResponder { return YES; }

- (void)metalFailed {
    if (!_metal || _fatal) return;
    [_metal.view removeFromSuperview];
    _metal = nil;
    if (_requiresMetal) {
        [self fail:@"The Metal renderer stopped. Use the auto or software renderer to allow recovery."];
    } else {
        [self simple:RDRedraw a:0];
    }
}

- (BOOL)updateViewport {
    CGSize size = self.bounds.size;
    CGFloat scale = self.traitCollection.displayScale;
    if (!isfinite(scale) || scale <= 0) scale = 1;
    if (!isfinite(size.width) || !isfinite(size.height) || size.width <= 0 || size.height <= 0) return NO;

    if (!_started) {
        if (radish_mobile_abi_version() != RADISH_MOBILE_ABI_VERSION) {
            [self fail:@"This launcher and the Radish application use different mobile ABI versions."];
            return NO;
        }
        if (radish_mobile_start(size.width, size.height, scale) < 0) {
            [self fail:@"Could not start the Radish application."];
            return NO;
        }
        _started = YES;
        [self simple:RDForeground a:1];
    }
    UIEdgeInsets safe = self.safeAreaInsets;
    // The undocked iPad keyboard should not collapse the entire vertical
    // viewport. UIKit's keyboard guide follows the docked keyboard by default.
    CGRect guide = self.keyboardLayoutGuide.layoutFrame;
    CGFloat overlap = CGRectGetMaxY(self.bounds) - CGRectGetMinY(guide);
    CGFloat keyboard = CGRectGetWidth(guide) > 0 && isfinite(overlap)
        ? MIN(size.height, MAX(0, overlap)) : 0;
    if (CGSizeEqualToSize(_size, size) && _scale == scale &&
        UIEdgeInsetsEqualToEdgeInsets(_safe, safe) && _keyboard == keyboard) return YES;
    if (radish_mobile_resize(size.width, size.height, scale, safe.top, safe.right,
                             safe.bottom, safe.left, keyboard) < 0) {
        [self fail:@"Could not size the Radish application."];
        return NO;
    }
    _size = size;
    _scale = scale;
    _safe = safe;
    _keyboard = keyboard;
    [_metal resize:self.bounds scale:scale];
    self.layer.contentsScale = scale;
    return YES;
}

- (void)frame:(CADisplayLink *)display {
    if (!_active || _fatal || !self.window || ![self updateViewport]) return;
    CFTimeInterval time = display.timestamp;
    double delta = _previousFrame ? MAX(0, (time - _previousFrame) * 1000) : 0;
    _previousFrame = time;

    RadishMobileFrame frame = {0};
    int32_t status = radish_mobile_frame(delta, &frame);
    if (status < 0) {
        [self fail:status == RADISH_MOBILE_CLOSED ? @"This Radish application has closed." : @"Radish could not draw this frame."];
        return;
    }
    if (status > 0) {
        if (!radish_ios_frame_valid(frame.rgba, frame.width, frame.height, frame.stride)) {
            [self fail:@"Radish returned an invalid mobile frame."];
            return;
        }
        if (_metal) {
            RadishPresentation result = [_metal present:frame];
            if (result == RadishPresentationRetry) [self simple:RDRedraw a:0];
            if (result == RadishPresentationFailed) [self metalFailed];
        } else if (!PresentSoftware(self.layer, frame)) {
            [self fail:@"Could not create the CoreGraphics fallback frame."];
        } else if (!_softwareAdvertised) {
            _softwareAdvertised = YES;
            [self reportReady:@"CoreGraphics"];
        }
    }
    // A runtime event or an accessibility read can replace the frame's byte
    // buffer; the host has finished the upload/copy by this point.
    if (!_fatal) [self readAccessibility];
}

- (void)endEditor {
    if (!_editor) return;
    _syncEditor = YES;
    if (_composing) [self send:RDPreedit x:_editorID y:0 a:0 b:0 text:@""];
    [_editor resignFirstResponder];
    SetEditorText(_editor, @"");
    _editor.hidden = YES;
    _editor.isAccessibilityElement = NO;
    _editor = nil;
    _editorID = 0;
    _committed = nil;
    _composing = NO;
    _editorDirty = NO;
    _syncEditor = NO;
    if (_active && self.window) [self becomeFirstResponder];
}

- (void)syncEditorState {
    NSNumber *identifier = Number(_editorState[@"id"]);
    int32_t nodeID = identifier.intValue;
    if (!_active || !_keyboardAllowed || nodeID <= 0 ||
        identifier.doubleValue != (double)nodeID || !Yes(_nodes[identifier], @"canEdit")) {
        [self endEditor];
        return;
    }

    NSDictionary *node = _nodes[identifier];
    BOOL secure = Yes(_editorState, @"secure");
    BOOL multiline = !secure && Yes(_editorState, @"multiline");
    RadishEditor *wanted = multiline ? _area : secure ? _secureField : _field;
    BOOL switching = _editorID != nodeID || _editor != wanted;
    if (switching) {
        [self endEditor];
        _editor = wanted;
        _editorID = nodeID;
        _editingSecure = secure;
        _editor.hidden = NO;
        _editor.isAccessibilityElement = YES;
    }

    // Bound a transparent first responder to the visual field so UIKit can
    // anchor its input UI. A temporarily clipped focus must not hide the IME.
    CGRect rect = CGRectIntersection(NodeFrame(node), self.bounds);
    _editor.accessibilityLabel = Text(node[@"name"]);
    _editor.frame = !CGRectIsNull(rect) && !CGRectIsEmpty(rect) ? rect : CGRectMake(0, 0, 1, 1);
    if (!_composing || switching) {
        NSString *text = Text(_editorState[@"text"]);
        _editingScratch = _editingSecure || ![_editorState[@"text"] isKindOfClass:NSString.class]
            || !Yes(_editorState, @"textComplete");
        _syncEditor = YES;
        if (_editingScratch) {
            if (switching) SetEditorText(_editor, @"");
            _committed = @"";
        } else {
            if (![EditorText(_editor) isEqualToString:text]) SetEditorText(_editor, text);
            _committed = text;
            NSData *utf8 = [text dataUsingEncoding:NSUTF8StringEncoding];
            NSInteger anchor = PositionForByte(utf8, [Number(_editorState[@"start"]) integerValue]);
            NSInteger cursor = PositionForByte(utf8, [Number(_editorState[@"end"]) integerValue]);
            if (anchor >= 0 && cursor >= 0) {
                UITextPosition *a = [_editor positionFromPosition:_editor.beginningOfDocument offset:MIN(anchor, cursor)];
                UITextPosition *b = [_editor positionFromPosition:_editor.beginningOfDocument offset:MAX(anchor, cursor)];
                if (a && b) {
                    UITextRange *current = _editor.selectedTextRange;
                    if (!current || [_editor comparePosition:current.start toPosition:a] != NSOrderedSame
                        || [_editor comparePosition:current.end toPosition:b] != NSOrderedSame) {
                        _editor.selectedTextRange = [_editor textRangeFromPosition:a toPosition:b];
                    }
                }
            }
        }
        _syncEditor = NO;
    }
    if (switching) [_editor becomeFirstResponder];
}

- (void)selection:(RadishEditor *)editor forText:(NSString *)text {
    UITextRange *range = editor.selectedTextRange;
    if (!range) return;
    NSInteger a = RadishUTF8ByteOffset(text, [editor offsetFromPosition:editor.beginningOfDocument toPosition:range.start]);
    NSInteger b = RadishUTF8ByteOffset(text, [editor offsetFromPosition:editor.beginningOfDocument toPosition:range.end]);
    if (a >= 0 && a <= INT32_MAX && b >= 0 && b <= INT32_MAX) {
        [self send:RDSelect x:_editorID y:0 a:(int32_t)a b:(int32_t)b text:nil];
    }
}

- (void)flushEditor {
    RadishEditor *editor = _editor;
    if (!editor || _syncEditor || !_started) return;
    NSString *present = EditorText(editor);
    UITextRange *marked = editor.markedTextRange;
    BOOL composing = marked && !marked.empty;
    if (composing) {
        NSString *part = [editor textInRange:marked];
        if (!_composing && !_editingScratch) {
            NSInteger left = [editor offsetFromPosition:editor.beginningOfDocument toPosition:marked.start];
            NSInteger right = [editor offsetFromPosition:editor.beginningOfDocument toPosition:marked.end];
            if (left >= 0 && left <= right && (NSUInteger)right <= present.length) {
                NSRange placeholder;
                NSString *base = [present stringByReplacingCharactersInRange:
                    NSMakeRange((NSUInteger)left, (NSUInteger)(right - left)) withString:@""];
                NSRange replaced = Difference(_committed, base, &placeholder);
                if ([_committed isEqualToString:base]) replaced = NSMakeRange((NSUInteger)left, 0);
                NSInteger start = RadishUTF8ByteOffset(_committed, (NSInteger)replaced.location);
                NSInteger end = RadishUTF8ByteOffset(_committed, (NSInteger)NSMaxRange(replaced));
                if (start >= 0 && start <= INT32_MAX && end >= 0 && end <= INT32_MAX) {
                    [self send:RDSelect x:_editorID y:0 a:(int32_t)start b:(int32_t)end text:nil];
                }
            }
        }
        _composing = YES;
        [self send:RDPreedit x:_editorID y:0 a:0 b:0 text:part ?: @""];
        return;
    }

    if (_composing) {
        _composing = NO;
        [self send:RDPreedit x:_editorID y:0 a:0 b:0 text:@""];
    }

    if (_editingScratch) {
        // A secure edit never reads the existing password back out of Carrot.
        // Commit this keystroke/paste once and immediately empty the native
        // mirror. The secure field's empty-delete handler sends Backspace.
        if (present.length) [self send:RDText x:_editorID y:0 a:0 b:0 text:present];
        _syncEditor = YES;
        SetEditorText(editor, @"");
        _syncEditor = NO;
    } else {
        if (![_committed isEqualToString:present]) {
            NSRange replacement;
            NSRange changed = Difference(_committed, present, &replacement);
            NSInteger a = RadishUTF8ByteOffset(_committed, (NSInteger)changed.location);
            NSInteger b = RadishUTF8ByteOffset(_committed, (NSInteger)NSMaxRange(changed));
            if (a >= 0 && a <= INT32_MAX && b >= 0 && b <= INT32_MAX) {
                int32_t status = [self send:RDReplace x:_editorID y:0 a:(int32_t)a b:(int32_t)b
                                       text:[present substringWithRange:replacement]];
                if (status > 0) {
                    _committed = present;
                    [self selection:editor forText:present];
                }
            }
        } else {
            [self selection:editor forText:present];
        }
    }
    _editorDirty = YES;
}

- (void)queueEdit:(RadishEditor *)editor {
    if (_syncEditor || _editQueued || _editor != editor) return;
    _editQueued = YES;
    int32_t idAtChange = _editorID;
    __weak RadishView *weakSelf = self;
    // UIKit can report selection, marked text and edited text in any order
    // during the same synchronous input operation. Read one stable snapshot.
    dispatch_async(dispatch_get_main_queue(), ^{
        RadishView *owner = weakSelf;
        if (!owner) return;
        owner->_editQueued = NO;
        if (owner->_editor == editor && owner->_editorID == idAtChange) [owner flushEditor];
    });
}

- (void)editorControlChanged:(UITextField *)field { [self queueEdit:field]; }
- (void)textFieldDidChangeSelection:(UITextField *)field { [self queueEdit:field]; }
- (void)textViewDidChange:(UITextView *)area { [self queueEdit:area]; }
- (void)textViewDidChangeSelection:(UITextView *)area { [self queueEdit:area]; }
- (BOOL)textFieldShouldReturn:(UITextField *)field {
    if (_editor == field) {
        [self flushEditor];
        [self send:RDKeyDown x:0 y:0 a:0 b:0 text:@"Enter"];
        [self send:RDKeyUp x:0 y:0 a:0 b:0 text:@"Enter"];
    }
    return NO;
}

static UIAccessibilityTraits NodeTraits(NSDictionary *node) {
    NSString *role = Text(node[@"role"]);
    UIAccessibilityTraits traits = UIAccessibilityTraitNone;
    if ([role isEqualToString:@"text"] || [role isEqualToString:@"label"]) traits |= UIAccessibilityTraitStaticText;
    if ([role isEqualToString:@"heading"] || [role isEqualToString:@"columnheader"]) traits |= UIAccessibilityTraitHeader;
    if ([role isEqualToString:@"img"] || [role isEqualToString:@"image"]) traits |= UIAccessibilityTraitImage;
    if (Yes(node, @"canActivate") || Yes(node, @"canEdit")) traits |= UIAccessibilityTraitButton;
    if (Yes(node, @"canSetNumber")) traits |= UIAccessibilityTraitAdjustable;
    if (!Yes(node, @"enabled")) traits |= UIAccessibilityTraitNotEnabled;
    if (Yes(node, @"selected")) traits |= UIAccessibilityTraitSelected;
    return traits;
}

- (void)installAccessibilityElements {
    NSMutableArray *accessible = [NSMutableArray arrayWithCapacity:_ordered.count];
    for (RadishAccessElement *element in _ordered) {
        NSNumber *nodeID = @(element.nodeID);
        NSDictionary *node = _nodes[nodeID];
        if (CGRectIsEmpty(NodeFrame(node))) continue;
        if (element.nodeID == _editorID && _editor.isFirstResponder) {
            [accessible addObject:_editor];
            continue;
        }
        if (element.accessibilityLabel.length || element.accessibilityValue.length ||
            Yes(node, @"canFocus") || Yes(node, @"canActivate") || Yes(node, @"canEdit") ||
            Yes(node, @"scrollable")) {
            [accessible addObject:element];
        }
    }
    self.accessibilityElements = accessible;
}

- (void)readAccessibility {
    RadishMobileBytes bytes = {0};
    if (radish_mobile_accessibility(&bytes) < 0 || !bytes.data || bytes.len == 0 || bytes.len > 16 * 1024 * 1024) return;
    if (_accessBytes.length == bytes.len && memcmp(_accessBytes.bytes, bytes.data, bytes.len) == 0) {
        if (_editorDirty) {
            _editorDirty = NO;
            [self syncEditorState];
            [self installAccessibilityElements];
        }
        return;
    }

    NSData *owned = [NSData dataWithBytes:bytes.data length:bytes.len];
    id root = [NSJSONSerialization JSONObjectWithData:owned options:0 error:NULL];
    if (![root isKindOfClass:NSDictionary.class]) return;
    NSDictionary *snapshot = root;
    id rawNodes = snapshot[@"nodes"];
    if (![rawNodes isKindOfClass:NSArray.class] || [rawNodes count] > 8192) return;

    _accessBytes = owned;
    NSMutableDictionary *nodes = [NSMutableDictionary dictionary];
    NSMutableDictionary *elements = [NSMutableDictionary dictionary];
    NSMutableArray *ordered = [NSMutableArray array];
    NSMutableArray<NSString *> *announcements = [NSMutableArray array];
    for (id raw in (NSArray *)rawNodes) {
        if (![raw isKindOfClass:NSDictionary.class]) continue;
        NSDictionary *record = raw;
        NSNumber *number = Number(record[@"id"]);
        int32_t nodeID = number.intValue;
        if (nodeID <= 0 || number.doubleValue != (double)nodeID || nodes[number]) continue;
        RadishAccessElement *element = _elements[number];
        if (!element) {
            element = [[RadishAccessElement alloc] initWithAccessibilityContainer:self];
            element.owner = self;
            element.nodeID = nodeID;
            element.accessibilityIdentifier = [NSString stringWithFormat:@"radish-%d", nodeID];
        }
        element.accessibilityFrameInContainerSpace = NodeFrame(record);
        element.accessibilityTraits = NodeTraits(record);
        element.accessibilityLabel = Text(record[@"name"]);
        element.accessibilityHint = Text(record[@"description"]);

        BOOL secure = Yes(record, @"secure");
        NSString *value = secure ? @"" : Text(record[@"value"]);
        NSNumber *checked = Number(record[@"checked"]);
        if (checked && !value.length) value = checked.boolValue ? NSLocalizedString(@"On", nil) : NSLocalizedString(@"Off", nil);
        element.accessibilityValue = value;
        nodes[number] = record;
        elements[number] = element;
        [ordered addObject:element];

        NSDictionary *previous = _nodes[number];
        if (_nodes && !secure && Yes(record, @"live") &&
            (!Yes(previous, @"live") || ![Text(previous[@"name"]) isEqualToString:element.accessibilityLabel]
             || ![Text(previous[@"value"]) isEqualToString:Text(record[@"value"])])) {
            NSString *announcement = value.length ? value : element.accessibilityLabel;
            if (announcement.length && announcements.count < 8) [announcements addObject:announcement];
        }
    }
    _nodes = nodes;
    _elements = elements;
    _ordered = ordered;
    id edit = snapshot[@"editor"];
    _editorState = [edit isKindOfClass:NSDictionary.class] ? edit : nil;
    _editorDirty = NO;
    [self syncEditorState];
    [self installAccessibilityElements];
    if (announcements.count && UIAccessibilityIsVoiceOverRunning()) {
        UIAccessibilityPostNotification(UIAccessibilityAnnouncementNotification,
                                       [announcements componentsJoinedByString:@", "]);
    }
}

- (BOOL)accessActivate:(int32_t)nodeID {
    NSDictionary *node = _nodes[@(nodeID)];
    if (!_active || !Yes(node, @"enabled")) return NO;
    if (Yes(node, @"canEdit")) {
        _keyboardAllowed = YES;
        int32_t result = [self simple:RDFocus a:nodeID];
        _editorDirty = YES;
        return result >= 0;
    }
    if (Yes(node, @"canActivate")) return [self simple:RDActivate a:nodeID] >= 0;
    return NO;
}

- (void)accessFocus:(int32_t)nodeID {
    NSDictionary *node = _nodes[@(nodeID)];
    // Reading a text field while flicking with VoiceOver should not open its
    // keyboard. UIKit activates that element on the separate double-tap.
    if (_active && Yes(node, @"enabled") && Yes(node, @"canFocus") && !Yes(node, @"canEdit")) {
        [self simple:RDFocus a:nodeID];
    }
}

- (void)accessAdjust:(int32_t)nodeID direction:(NSInteger)direction {
    NSDictionary *node = _nodes[@(nodeID)];
    NSNumber *number = Number(node[@"number"]);
    if (!_active || !Yes(node, @"enabled") || !Yes(node, @"canSetNumber") || !number) return;
    double step = [Number(node[@"step"]) doubleValue];
    double next = number.doubleValue + direction * (step > 0 ? step : 1);
    NSNumber *min = Number(node[@"minimum"]), *max = Number(node[@"maximum"]);
    if (min) next = MAX(next, min.doubleValue);
    if (max) next = MIN(next, max.doubleValue);
    if (isfinite(next)) [self send:RDNumber x:next y:0 a:nodeID b:0 text:nil];
}

- (BOOL)accessScroll:(int32_t)nodeID direction:(UIAccessibilityScrollDirection)direction {
    if (!_active) return NO;
    int32_t scroll = 0;
    switch (direction) {
        case UIAccessibilityScrollDirectionUp: scroll = 1; break;
        case UIAccessibilityScrollDirectionDown: scroll = 2; break;
        case UIAccessibilityScrollDirectionLeft: scroll = 3; break;
        case UIAccessibilityScrollDirectionRight: scroll = 4; break;
        default: break;
    }
    // A semantic leaf can still be scrolled through an ancestor container.
    NSNumber *parent = @(nodeID);
    for (NSUInteger i = 0; i < _nodes.count && parent.intValue > 0; ++i) {
        NSDictionary *node = _nodes[parent];
        if (scroll && Yes(node, @"scrollable")) {
            if ([self send:RDScroll x:0 y:0 a:parent.intValue b:scroll text:nil] > 0) {
                UIAccessibilityPostNotification(UIAccessibilityPageScrolledNotification, nil);
                return YES;
            }
        }
        parent = Number(node[@"parent"]);
    }
    return NO;
}

- (void)prepareTouchAt:(CGPoint)point {
    _scroller = NO;
    _directDrag = NO;
    for (RadishAccessElement *element in _ordered.reverseObjectEnumerator) {
        NSNumber *nodeID = @(element.nodeID);
        NSDictionary *node = _nodes[nodeID];
        if (!CGRectContainsPoint(NodeFrame(node), point)) continue;
        NSString *role = Text(node[@"role"]);
        _directDrag = Yes(node, @"pointerDrag") || Yes(node, @"canEdit") || Yes(node, @"canSetNumber")
            || [role isEqualToString:@"separator"] || [role isEqualToString:@"canvas"];
        for (NSUInteger i = 0; i < _nodes.count && nodeID.intValue > 0; ++i) {
            NSDictionary *ancestor = _nodes[nodeID];
            if (Yes(ancestor, @"scrollable")) {
                _scroller = YES;
                break;
            }
            nodeID = Number(ancestor[@"parent"]);
        }
        break;
    }
}

- (void)touchesBegan:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    (void)event;
    // The shared Radish pointer model is single-contact. Secondary touches
    // can't steal the primary capture or accidentally activate its button.
    if (!_active || !_started || _touch) return;
    _touch = touches.anyObject;
    if (!_touch) return;
    _touchStart = _touchLast = [_touch locationInView:self];
    _panning = NO;
    _contextOpened = NO;
    [self prepareTouchAt:_touchStart];
    if (_editor) [self flushEditor];
    [self send:RDDown x:_touchStart.x y:_touchStart.y a:0 b:0 text:nil];
}

- (void)touchesMoved:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    (void)event;
    if (!_touch || ![touches containsObject:_touch] || _contextOpened) return;
    CGPoint point = [_touch locationInView:self];
    double dx = _touchLast.x - point.x, dy = _touchLast.y - point.y;
    if (!_panning && _scroller && !_directDrag) {
        dx = _touchStart.x - point.x;
        dy = _touchStart.y - point.y;
        // Classify a touch inside a scroller before forwarding movement.
        // Small scroll attempts must not first drag a pressed widget.
        if (hypot(dx, dy) < 8) return;
        [self simple:RDCancelPointer a:0];
        _panning = YES;
    }
    if (_panning) {
        [self send:RDWheel x:_touchStart.x y:_touchStart.y a:radish_ios_scroll_delta(dx)
                  b:radish_ios_scroll_delta(dy) text:nil];
    } else {
        [self send:RDDrag x:point.x y:point.y a:0 b:0 text:nil];
    }
    _touchLast = point;
}

- (void)touchesEnded:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    (void)event;
    if (!_touch || ![touches containsObject:_touch]) return;
    if (!_panning && !_contextOpened) {
        CGPoint point = [_touch locationInView:self];
        _keyboardAllowed = YES;
        _editorDirty = YES;
        // Radish owns the tap history and derives double-click from Up.
        [self send:RDUp x:point.x y:point.y a:0 b:0 text:nil];
    }
    _touch = nil;
    _contextOpened = NO;
}

- (void)touchesCancelled:(NSSet<UITouch *> *)touches withEvent:(UIEvent *)event {
    (void)event;
    if (!_touch || ![touches containsObject:_touch]) return;
    [self simple:RDCancelPointer a:0];
    _touch = nil;
    _contextOpened = NO;
}

- (void)longPressed:(UILongPressGestureRecognizer *)gesture {
    if (gesture.state != UIGestureRecognizerStateBegan || !_touch || _panning) return;
    _contextOpened = YES;
    [self simple:RDCancelPointer a:0];
    CGPoint point = [gesture locationInView:self];
    [self send:RDContext x:point.x y:point.y a:0 b:0 text:nil];
}

- (BOOL)accessibilityPerformEscape {
    if (!_active || !_started) return NO;
    if (_editor) [self flushEditor];
    if (_composing) {
        // The first Escape cancels marked text without resigning the editor.
        // Set rather than unmark: unmarkText itself would commit the candidate.
        _syncEditor = YES;
        SetEditorText(_editor, _committed ?: @"");
        _syncEditor = NO;
        _composing = NO;
        [self send:RDPreedit x:_editorID y:0 a:0 b:0 text:@""];
        _editorDirty = YES;
        return YES;
    }
    if ([self simple:RDBack a:0] > 0) {
        _keyboardAllowed = NO;
        [self endEditor];
        return YES;
    }
    return NO;
}

// UIKey.keyCode uses HID Usage Page 0x07 (Keyboard/Keypad). Keep textual
// insertion in UITextInput; this table only names non-text navigation keys.
static NSString *KeyName(UIKey *key) {
    switch (key.keyCode) {
        case 0x28: case 0x58: return @"Enter";
        case 0x29: return @"Escape";
        case 0x2a: return @"Backspace";
        case 0x2b: return @"Tab";
        case 0x2c: return @" ";
        case 0x4a: return @"Home";
        case 0x4b: return @"PageUp";
        case 0x4c: return @"Delete";
        case 0x4d: return @"End";
        case 0x4e: return @"PageDown";
        case 0x4f: return @"ArrowRight";
        case 0x50: return @"ArrowLeft";
        case 0x51: return @"ArrowDown";
        case 0x52: return @"ArrowUp";
        default: break;
    }
    if (key.keyCode >= 0x3a && key.keyCode <= 0x45)
        return [NSString stringWithFormat:@"F%ld", (long)(key.keyCode - 0x3a + 1)];
    return key.charactersIgnoringModifiers;
}

- (NSSet<UIPress *> *)processPresses:(NSSet<UIPress *> *)presses down:(BOOL)down {
    NSMutableSet<UIPress *> *unhandled = [NSMutableSet set];
    for (UIPress *press in presses) {
        UIKey *key = press.key;
        NSString *name = key ? KeyName(key) : nil;
        if (!_active || !_started || !name.length || (_editor && key.keyCode != 0x29 && key.keyCode != 0x2b)) {
            [unhandled addObject:press];
            continue;
        }
        if ([name isEqualToString:@"Escape"]) {
            if (down) [self accessibilityPerformEscape];
            continue;
        }
        if ([name isEqualToString:@"Tab"] && down) {
            if (_editor) [self flushEditor];
            _keyboardAllowed = YES;
        }
        UIKeyModifierFlags held = key.modifierFlags;
        int32_t mods = ((held & UIKeyModifierShift) ? 1 : 0) |
            ((held & UIKeyModifierControl) ? 2 : 0) | ((held & UIKeyModifierAlternate) ? 4 : 0) |
            ((held & UIKeyModifierCommand) ? 8 : 0);
        [self send:down ? RDKeyDown : RDKeyUp x:0 y:0 a:mods b:0 text:name];
    }
    return unhandled;
}

- (void)pressesBegan:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *unhandled = [self processPresses:presses down:YES];
    if (unhandled.count) [super pressesBegan:unhandled withEvent:event];
}
- (void)pressesEnded:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *unhandled = [self processPresses:presses down:NO];
    if (unhandled.count) [super pressesEnded:unhandled withEvent:event];
}
- (void)pressesCancelled:(NSSet<UIPress *> *)presses withEvent:(UIPressesEvent *)event {
    NSSet *unhandled = [self processPresses:presses down:NO];
    if (unhandled.count) [super pressesCancelled:unhandled withEvent:event];
}
@end

@interface RadishController : UIViewController
@end
@implementation RadishController
- (void)loadView { self.view = [[RadishView alloc] initWithFrame:CGRectZero]; }
@end

@interface RadishSceneDelegate : UIResponder <UIWindowSceneDelegate>
@property(nonatomic, strong) UIWindow *window;
@end
@implementation RadishSceneDelegate
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    (void)session; (void)options;
    if (![scene isKindOfClass:UIWindowScene.class]) return;
    self.window = [[UIWindow alloc] initWithWindowScene:(UIWindowScene *)scene];
    self.window.rootViewController = [RadishController new];
    [self.window makeKeyAndVisible];
}
- (void)sceneDidBecomeActive:(UIScene *)scene {
    (void)scene;
    [(RadishView *)self.window.rootViewController.view activate];
}
- (void)sceneWillResignActive:(UIScene *)scene {
    (void)scene;
    [(RadishView *)self.window.rootViewController.view deactivate];
}
- (void)sceneDidDisconnect:(UIScene *)scene {
    (void)scene;
    [(RadishView *)self.window.rootViewController.view stop];
    self.window = nil;
}
@end

@interface RadishApplicationDelegate : UIResponder <UIApplicationDelegate>
@end
@implementation RadishApplicationDelegate
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass(RadishApplicationDelegate.class));
    }
}
