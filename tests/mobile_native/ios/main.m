/* The iOS half of the check: a CAMetalLayer view that hands its layer to app.ct.
 *
 * The simulator has no command that resizes a window or places a phone call, so
 * the app does both to itself: it changes the layer's drawable size and posts
 * the notification that AVAudioSession posts when a call begins and ends. */
#import <AVFoundation/AVFoundation.h>
#import <QuartzCore/CAMetalLayer.h>
#import <UIKit/UIKit.h>

#include <stdio.h>

#include "../smoke.h"

static void report(const char *line) {
    printf("SMOKE %s\n", line);
    fflush(stdout);
}

@interface SmokeView : UIView
@end

@implementation SmokeView
+ (Class)layerClass {
    return [CAMetalLayer class];
}
@end

@interface SmokeScene : UIResponder <UIWindowSceneDelegate>
@property(strong, nonatomic) UIWindow *window;
@end

@implementation SmokeScene {
    SmokeView *_view;
    CADisplayLink *_link;
    uint32_t _width, _height;
    int _frame;
    BOOL _background;
}

- (void)scene:(UIScene *)scene
    willConnectToSession:(UISceneSession *)session
                 options:(UISceneConnectionOptions *)options {
    (void)session, (void)options;
    UIWindowScene *place = (UIWindowScene *)scene;
    self.window = [[UIWindow alloc] initWithWindowScene:place];
    UIViewController *controller = [UIViewController new];
    _view = [[SmokeView alloc] initWithFrame:self.window.bounds];
    controller.view = _view;
    self.window.rootViewController = controller;
    [self.window makeKeyAndVisible];

    CGFloat scale = place.screen.scale;
    _view.contentScaleFactor = scale;
    _width = (uint32_t)(_view.bounds.size.width * scale);
    _height = (uint32_t)(_view.bounds.size.height * scale);
    ((CAMetalLayer *)_view.layer).drawableSize = CGSizeMake(_width, _height);

    smoke_open(report);
    [self attach];
    _link = [CADisplayLink displayLinkWithTarget:self selector:@selector(tick)];
    [_link addToRunLoop:NSRunLoop.mainRunLoop forMode:NSRunLoopCommonModes];
}

- (void)attach {
    smoke_attach((uint64_t)(uintptr_t)(__bridge void *)_view.layer, 0, _width, _height);
}

- (void)resize:(uint32_t)width by:(uint32_t)height {
    if (width != 0 && height != 0) {
        ((CAMetalLayer *)_view.layer).drawableSize = CGSizeMake(width, height);
    }
    smoke_resize(width, height);
}

- (void)interrupt:(AVAudioSessionInterruptionType)type {
    NSMutableDictionary *info = [@{AVAudioSessionInterruptionTypeKey : @(type)} mutableCopy];
    if (type == AVAudioSessionInterruptionTypeEnded) {
        info[AVAudioSessionInterruptionOptionKey] = @(AVAudioSessionInterruptionOptionShouldResume);
    }
    [NSNotificationCenter.defaultCenter postNotificationName:AVAudioSessionInterruptionNotification
                                                      object:AVAudioSession.sharedInstance
                                                    userInfo:info];
    report(smoke_audio_held() ? "session interrupted" : "session resumed");
}

- (void)tick {
    if (_background) {
        return;
    }
    smoke_frame();
    switch (++_frame) {
        case 20:
            [self interrupt:AVAudioSessionInterruptionTypeBegan];
            break;
        case 40:
            [self interrupt:AVAudioSessionInterruptionTypeEnded];
            break;
        case 60:
            [self resize:_width / 2 by:_height / 2];
            break;
        case 120:
            [self resize:_width by:_height];
            break;
        case 180:
            smoke_rebuild();
            [self attach];
            break;
    }
}

- (void)sceneDidEnterBackground:(UIScene *)scene {
    (void)scene;
    _background = YES;
    smoke_hold(1);
    [self resize:0 by:0];
}

- (void)sceneWillEnterForeground:(UIScene *)scene {
    (void)scene;
    /* This also runs once at launch, before there is anything to resume. */
    if (!_background) {
        return;
    }
    _background = NO;
    smoke_hold(0);
    [self resize:_width by:_height];
}
@end

@interface SmokeDelegate : UIResponder <UIApplicationDelegate>
@end

@implementation SmokeDelegate
@end

int main(int argc, char **argv) {
    @autoreleasepool {
        return UIApplicationMain(argc, argv, nil, NSStringFromClass([SmokeDelegate class]));
    }
}
