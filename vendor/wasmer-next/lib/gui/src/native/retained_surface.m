#import <AppKit/AppKit.h>
#import <QuartzCore/QuartzCore.h>
#include <stddef.h>
#include <stdint.h>

typedef struct {
    uint64_t node;
    uint64_t item;
    void *surface;
    uint32_t kind;
    float destination[4];
    float clip[4];
    float source[4];
    float color[4];
} WasmerCocoaLayer;

_Static_assert(offsetof(WasmerCocoaLayer, destination) == 28, "WasmerCocoaLayer");
_Static_assert(sizeof(WasmerCocoaLayer) == 96, "WasmerCocoaLayer");

@interface WasmerMetalLayer : CAMetalLayer
@property(atomic, weak) id<CAMetalDrawable> lastDrawable;
@end

@implementation WasmerMetalLayer
- (id<CAMetalDrawable>)nextDrawable
{
    id<CAMetalDrawable> drawable = [super nextDrawable];
    self.lastDrawable = drawable;
    return drawable;
}
@end

@interface WasmerFallbackPresentation : NSObject
@property(assign) void *context;
@property(assign) void (*dispose)(void *);
@end

@implementation WasmerFallbackPresentation
- (void)dealloc
{
    _dispose(_context);
}
@end

@interface WasmerCocoaScene : NSObject
@property(weak) WasmerMetalLayer *windowLayer;
@property(strong) CALayer *rootLayer;
@property(strong) NSDictionary<NSData *, CALayer *> *layers;
@end

@implementation WasmerCocoaScene
@end

void *wasmer_gui_cocoa_scene_create(void *rawView)
{
    @autoreleasepool {
        NSView *view = (__bridge NSView *)rawView;
        WasmerMetalLayer *windowLayer = [WasmerMetalLayer new];
        view.wantsLayer = YES;
        view.layer = windowLayer;
        if (view.window)
            windowLayer.contentsScale = view.window.backingScaleFactor;

        WasmerCocoaScene *scene = [WasmerCocoaScene new];
        scene.windowLayer = windowLayer;
        scene.rootLayer = [CALayer layer];
        scene.rootLayer.anchorPoint = CGPointZero;
        // CSS and the layer payload run downwards from the top left.
        scene.rootLayer.geometryFlipped = ![windowLayer contentsAreFlipped];
        scene.rootLayer.masksToBounds = YES;
        scene.rootLayer.hidden = YES;
        [windowLayer addSublayer:scene.rootLayer];
        return (__bridge_retained void *)scene;
    }
}

void *wasmer_gui_cocoa_scene_metal_layer(void *opaque)
{
    WasmerCocoaScene *scene = (__bridge WasmerCocoaScene *)opaque;
    return (__bridge void *)scene.windowLayer;
}

void wasmer_gui_cocoa_scene_watch_fallback(void *opaque, void *context,
    void (*presented)(void *), void (*dispose)(void *))
{
    @autoreleasepool {
        WasmerCocoaScene *scene = (__bridge WasmerCocoaScene *)opaque;
        WasmerFallbackPresentation *watch = [WasmerFallbackPresentation new];
        watch.context = context;
        watch.dispose = dispose;
        // Dawn holds the matching drawable until its swap-chain present
        // consumes it. Keep only a weak reference on the layer.
        id<CAMetalDrawable> drawable = scene.windowLayer.lastDrawable;
        [drawable addPresentedHandler:^(id<MTLDrawable> result) {
            if (result.presentedTime > 0)
                presented(watch.context);
        }];
    }
}

static CGRect rectangle(const float values[4])
{
    return CGRectMake(values[0], values[1], values[2], values[3]);
}

static CGColorRef color(const float values[4])
{
    static CGColorSpaceRef sRGB;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        sRGB = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    });
    CGFloat components[] = { values[0], values[1], values[2], values[3] };
    return CGColorCreate(sRGB, components);
}

static void applyLayer(CALayer *layer, const WasmerCocoaLayer *item, CGRect bounds, float scale)
{
    CGRect destination = rectangle(item->destination);
    CGRect visible = CGRectIntersection(CGRectIntersection(destination, rectangle(item->clip)), bounds);
    bool hidden = CGRectIsEmpty(visible);
    if (layer.hidden != hidden)
        layer.hidden = hidden;
    if (hidden) {
        if (layer.contents)
            layer.contents = nil;
        return;
    }
    if (!CGRectEqualToRect(layer.frame, visible))
        layer.frame = visible;
    if (layer.contentsScale != scale)
        layer.contentsScale = scale;
    if (item->kind) {
        id contents = (__bridge id)item->surface;
        if (layer.contents != contents)
            layer.contents = contents;
        if (layer.backgroundColor)
            layer.backgroundColor = NULL;

        // Clipping an axis-aligned item gives the same coverage with one
        // layer. Adjust the source so the clipping never shrinks it.
        CGRect source = rectangle(item->source);
        source.origin.x += (visible.origin.x - destination.origin.x) / destination.size.width * source.size.width;
        source.origin.y += (visible.origin.y - destination.origin.y) / destination.size.height * source.size.height;
        source.size.width *= visible.size.width / destination.size.width;
        source.size.height *= visible.size.height / destination.size.height;
        if (!CGRectEqualToRect(layer.contentsRect, source))
            layer.contentsRect = source;

        CALayerContentsFilter filter = item->kind == 2 ? kCAFilterNearest : kCAFilterLinear;
        if (layer.magnificationFilter != filter)
            layer.magnificationFilter = filter;
        if (layer.minificationFilter != filter)
            layer.minificationFilter = filter;
    } else {
        if (layer.contents)
            layer.contents = nil;
        CGColorRef fill = color(item->color);
        if (!layer.backgroundColor || !CGColorEqualToColor(layer.backgroundColor, fill))
            layer.backgroundColor = fill;
        CGColorRelease(fill);
    }
}

void wasmer_gui_cocoa_scene_present(void *opaque, const WasmerCocoaLayer *input, size_t count,
    double width, double height, float scale, bool replace)
{
    @autoreleasepool {
        WasmerCocoaScene *scene = (__bridge WasmerCocoaScene *)opaque;
        CALayer *root = scene.rootLayer;
        CGRect bounds = CGRectMake(0, 0, width, height);
        NSMutableDictionary<NSData *, CALayer *> *layers = nil;
        NSMutableArray<CALayer *> *order = nil;
        if (replace) {
            layers = [NSMutableDictionary dictionaryWithCapacity:count];
            order = [NSMutableArray arrayWithCapacity:count];
        }
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        if (!CGRectEqualToRect(root.bounds, bounds))
            root.bounds = bounds;
        if (root.contentsScale != scale)
            root.contentsScale = scale;
        for (size_t i = 0; i < count; ++i) {
            const WasmerCocoaLayer *item = &input[i];
            const uint64_t ident[] = { item->node, item->item };
            NSData *key = [NSData dataWithBytes:ident length:sizeof(ident)];
            CALayer *layer = scene.layers[key];
            if (!layer)
                layer = [CALayer layer];
            applyLayer(layer, item, bounds, scale);
            if (replace) {
                layers[key] = layer;
                [order addObject:layer];
            }
        }
        if (replace) {
            if (![root.sublayers isEqualToArray:order])
                root.sublayers = order;
            scene.layers = layers;
        }
        root.hidden = NO;
        [CATransaction commit];
        // Cocoa's scrolling thread does this immediately after repositioning.
        [CATransaction flush];
    }
}

void wasmer_gui_cocoa_scene_hide(void *opaque)
{
    @autoreleasepool {
        WasmerCocoaScene *scene = (__bridge WasmerCocoaScene *)opaque;
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        scene.rootLayer.hidden = YES;
        scene.rootLayer.sublayers = nil;
        scene.layers = nil;
        [CATransaction commit];
        [CATransaction flush];
    }
}

void wasmer_gui_cocoa_scene_destroy(void *opaque)
{
    @autoreleasepool {
        WasmerCocoaScene *scene = (__bridge_transfer WasmerCocoaScene *)opaque;
        [CATransaction begin];
        [CATransaction setDisableActions:YES];
        [scene.rootLayer removeFromSuperlayer];
        [CATransaction commit];
        [CATransaction flush];
    }
}
