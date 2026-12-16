#import <Metal/Metal.h>
#import <QuartzCore/QuartzCore.h>

// A CAMetalLayer that remembers the drawable it last handed out. A renderer
// that takes drawables itself (Dawn) presents them without saying which; the
// layer's owner asks right after, and can then learn when it is displayed.
@interface WasmerFeedbackMetalLayer : CAMetalLayer
@property(atomic, weak) id<CAMetalDrawable> lastDrawable;
@end

@implementation WasmerFeedbackMetalLayer
- (id<CAMetalDrawable>)nextDrawable
{
    id<CAMetalDrawable> drawable = [super nextDrawable];
    self.lastDrawable = drawable;
    return drawable;
}
@end

void *wasmer_gui_surface_feedback_layer_new(void)
{
    @autoreleasepool {
        return (__bridge_retained void *)[WasmerFeedbackMetalLayer new];
    }
}

// The drawable the layer last handed out, retained, which the layer then
// forgets; NULL if there is none or the layer is not a feedback layer.
void *wasmer_gui_surface_feedback_layer_take_drawable(void *rawLayer)
{
    @autoreleasepool {
        id layer = (__bridge id)rawLayer;
        if (![layer isKindOfClass:[WasmerFeedbackMetalLayer class]])
            return NULL;
        WasmerFeedbackMetalLayer *feedback = layer;
        id<CAMetalDrawable> drawable = feedback.lastDrawable;
        feedback.lastDrawable = nil;
        return drawable ? (__bridge_retained void *)drawable : NULL;
    }
}

// Calls `callback(context, presentedTime)` once the drawable is on the display
// (its presentedTime, on CACurrentMediaTime's clock) or will never be (0).
// Takes over the reference the caller holds. Add before the drawable is
// presented.
void wasmer_gui_surface_drawable_on_presented(void *rawDrawable, void (*callback)(void *, double), void *context)
{
    @autoreleasepool {
        id<MTLDrawable> drawable = (__bridge_transfer id<MTLDrawable>)rawDrawable;
        [drawable addPresentedHandler:^(id<MTLDrawable> shown) {
            callback(context, shown.presentedTime);
        }];
    }
}

// Gives up a reference to a feedback layer or to a drawable it handed out.
void wasmer_gui_surface_feedback_release(void *rawObject)
{
    @autoreleasepool {
        id object = (__bridge_transfer id)rawObject;
        (void)object;
    }
}

double wasmer_gui_surface_host_time(void)
{
    return CACurrentMediaTime();
}
