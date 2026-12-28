#import "FBStage.h"
#import "FBRefresh.h"

#import <QuartzCore/QuartzCore.h>
#import <math.h>

static const CGFloat FBStageWidth = 260.0;
static const CGFloat FBStageHeight = 96.0;
// The supplied A2442 asset is 252×92. The stage is 260×96, so every hardware
// coordinate below is the locked asset coordinate translated by (+4, +2).
static const CGFloat FBVentX = 125.4;
static const CGFloat FBVentY = 81.7;

enum { FBCool, FBWarm, FBHot, FBEmber };

typedef NS_OPTIONS(NSInteger, FBMotion) {
    FBHasAir = 1 << 1, FBSurge = 1 << 2, FBCruise = 1 << 3, FBAnimated = 1 << 4,
    FBHasTemperature = 1 << 5
};

static const unsigned Palette[2][4] = {
    {0x4A5D6B, 0x8A5316, 0x8E4A2A, 0x8C3A24},
    {0xA9BCC9, 0xE3A857, 0xE08A5E, 0xEE7A5C}
};

static CGFloat Feather(CGFloat t) {
    t = fmax(0, fmin(1, t));
    return t * t * (3 - 2 * t);
}

// A single cubic Bezier in sRGB. Amber and copper bend the path toward
// warm hues without introducing any intermediate temperature thresholds.
static NSColor *AirColor(BOOL dark, CGFloat t) {
    const unsigned *palette = Palette[dark ? 1 : 0];
    const CGFloat u = 1 - t;
    CGFloat rgb[3];
    for (int i = 0; i < 3; i++) {
        const unsigned shift = 16 - i * 8;
        CGFloat a = (palette[FBCool] >> shift) & 255;
        CGFloat b = (palette[FBWarm] >> shift) & 255;
        CGFloat c = (palette[FBHot] >> shift) & 255;
        CGFloat d = (palette[FBEmber] >> shift) & 255;
        rgb[i] = (u*u*u*a + 3*u*u*t*b + 3*u*t*t*c + t*t*t*d) / 255.0;
    }
    return [NSColor colorWithSRGBRed:rgb[0] green:rgb[1] blue:rgb[2] alpha:1];
}

// Two connected cubic segments. The jet leaves the hinge almost horizontally,
// then spreads and curls as it slows. The still and animated views use the
// same trajectory, including when Reduce Motion is toggled while open.
typedef struct { CGPoint p[7]; } FBFlightPath;

static FBFlightPath FlightPath(CGFloat reach, CGFloat lift, CGFloat bend, CGFloat eddy) {
    const CGFloat x = FBVentX - .6 * lift;
    const CGFloat y = FBVentY - 1.6 * lift + .7 * eddy;
    const CGFloat length = reach * (103 - 12 * lift + 8 * bend);
    const CGFloat rise = reach * (10 + 41 * lift + 3 * eddy);
    const CGPoint mid = CGPointMake(x - length * .48, y - rise * .24 - reach * (1.5 + 3.6 * bend));
    const CGPoint tangent = CGPointMake(-length * .15, -rise * .20 + reach * 1.9 * eddy);
    return (FBFlightPath){{
        {x, y},
        {x - length * .17, y - reach * (1.9 + 2.4 * lift + 1.6 * bend)},
        {mid.x - tangent.x, mid.y - tangent.y},
        mid,
        {mid.x + tangent.x, mid.y + tangent.y},
        {x - length * .89, y - rise * .83 + reach * 9 * eddy},
        {x - length, y - rise}
    }};
}

static CGPoint FlightPoint(FBFlightPath path, CGFloat fraction) {
    const CGPoint *p = path.p;
    CGFloat t = fraction * 2;
    if (t >= 1) { p += 3; t -= 1; }
    CGFloat u = 1 - t;
    return CGPointMake(u*u*u*p[0].x + 3*u*u*t*p[1].x + 3*u*t*t*p[2].x + t*t*t*p[3].x,
                       u*u*u*p[0].y + 3*u*u*t*p[1].y + 3*u*t*t*p[2].y + t*t*t*p[3].y);
}

// One 2x alpha tile per cached pattern. Follow the same cubics as the dust,
// spreading the light by the local variance of the stream. With no airflow
// only the small pool of reflected light at the hinge remains.
enum { FBGlowScale = 2, FBGlowSize = 48, FBGlowPixels = FBGlowSize * FBGlowScale };
static const CGRect FBGlowFrame = {{84, 48}, {FBGlowSize, FBGlowSize}};

static id HingeCoverage(const FBFlightPath *paths, NSInteger count, CGFloat reach) {
    const int steps = 96;
    CGFloat sum[FBGlowPixels] = {0}, squares[FBGlowPixels] = {0};
    for (NSInteger k = 0; k < count; k++) {
        // x decreases monotonically. Walk each flight once, interpolating
        // the crossing of each column between adjacent samples.
        CGPoint a = paths[k].p[0], b = a;
        int step = 0;
        for (int i = FBGlowPixels - 1; i >= 0; i--) {
            CGFloat x = FBGlowFrame.origin.x + (i + .5) / FBGlowScale;
            while (b.x > x && step < steps) {
                a = b;
                b = FlightPoint(paths[k], (CGFloat)++step / steps);
            }
            CGFloat y = b.y;
            if (a.x > b.x && x > b.x) y += (a.y - b.y) * (x - b.x) / (a.x - b.x);
            sum[i] += y;
            squares[i] += y * y;
        }
    }
    CGContextRef ctx = CGBitmapContextCreate(NULL, FBGlowPixels, FBGlowPixels, 8,
        FBGlowPixels, NULL, (CGBitmapInfo)kCGImageAlphaOnly);
    if (!ctx) return nil;
    uint8_t *pixels = CGBitmapContextGetData(ctx);
    const CGFloat falloff = count ? 9 + 5 * reach : 5;
    for (int i = 0; i < FBGlowPixels; i++) {
        CGFloat x = FBGlowFrame.origin.x + (i + .5) / FBGlowScale;
        CGFloat center = count ? sum[i] / count : FBVentY;
        CGFloat variance = count ? fmax(0, squares[i] / count - center * center) : 0;
        CGFloat dx = x - FBVentX + (count ? 2 : 0);
        CGFloat width2 = 10 + variance + .025 * dx * dx;
        CGFloat energy = exp(-.5 * dx * dx / (falloff * falloff)) * sqrt(10 / width2);
        for (int j = 0; j < FBGlowPixels; j++) {
            CGFloat y = FBGlowFrame.origin.y + (j + .5) / FBGlowScale;
            CGFloat dy = y - center;
            // Feather into the rear edge of the lid, never across its face.
            CGFloat behindLid = Feather((129.9 + .268 * (y - 82.59) - x) / 5.6);
            CGFloat alpha = energy * exp(-.5 * dy * dy / width2) * behindLid;
            pixels[j * FBGlowPixels + i] = (uint8_t)lround(255 * alpha);
        }
    }
    id image = CFBridgingRelease(CGBitmapContextCreateImage(ctx));
    CGContextRelease(ctx);
    return image;
}

// Time in one stream is measured in seconds of travel at its final speed.
// The integral of a speed ramp must have nonzero slopes at BOTH ends: an
// ordinary ease-in/ease-out on position would stop the wind twice.
typedef struct {
    CFTimeInterval start, duration;
    CGFloat initialRate;
} FBWindClock;

static const double FBHandle = .45;

static CAMediaTimingFunction *WindTiming(CGFloat rate) {
    CGFloat mean = (rate + 1) * .5;
    return [CAMediaTimingFunction functionWithControlPoints:FBHandle :FBHandle*rate/mean
                                                           :1-FBHandle :1-FBHandle/mean];
}

// Evaluate the very same cubic only when changing streams. This also lets
// a reversal midway through a ramp inherit the current speed and phase.
static double WindTime(FBWindClock clock, double now, double *rate) {
    double t = fmax(0, now - clock.start);
    double mean = (clock.initialRate + 1) * .5;
    if (t >= clock.duration) {
        *rate = 1;
        return t + (mean - 1) * clock.duration;
    }
    double x = t / clock.duration, u = x;
    const double a = 3 * FBHandle - 1;
    // x(u) = u + a*u*(1-u)*(1-2*u), strictly increasing.
    for (int i = 0; i < 4; i++)
        u -= (u + a*u*(1-u)*(1-2*u) - x) / (1 + a*(1-6*u*(1-u)));
    double bend = 3 * FBHandle * (mean - 1);
    *rate = mean + bend * (1-2*u) / (1 + a*(1-6*u*(1-u)));
    return mean * t + clock.duration * bend * u * (1-u);
}

// Cache the three speed patterns. No timers or per-frame sampling in the app.
@interface FBAirPattern : NSObject
@property(nonatomic,strong) id coverage;
@property(nonatomic) CGFloat speed;
@property(nonatomic,copy) NSArray<CAShapeLayer *> *particles;
@property(nonatomic,copy) NSArray<CAAnimationGroup *> *flights;
@end
@implementation FBAirPattern
@end

@interface FBStage ()
@property (nonatomic, strong) CALayer *wellLayer;
@property (nonatomic, strong) CALayer *motesLayer;
@property (nonatomic, strong) CALayer *chassisLayer;
@property (nonatomic, strong) CALayer *thermalSheen;
@property (nonatomic) NSInteger lastVisualKey;
@end

@implementation FBStage {
    CAFrameRateRange _refreshRange;
    FBAirPattern *_patterns[3];
    FBAirPattern *_attached;
    CALayer *_outgoing;
    FBWindClock _wind;
    BOOL _chassisBuilt, _chassisDark;
    id _restingCoverage;
    CGFloat _airMix;
}

- (instancetype)initWithFrame:(NSRect)frame {
    self = [super initWithFrame:frame];
    if (self) {
        self.wantsLayer = YES;
        self.layer.backgroundColor = NSColor.clearColor.CGColor;
        self.layer.masksToBounds = NO;
        [self fbBuildLayers];
        self.lastVisualKey = NSIntegerMin;
        [self updateTemperature:NAN rpm:NAN surge:NO dark:NO animated:NO];
    }
    return self;
}

- (BOOL)isFlipped {
    return YES;
}

- (void)setFrameSize:(NSSize)newSize {
    [super setFrameSize:newSize];
    [self fbLayoutLayers];
}

- (void)fbBuildLayers {
    self.wellLayer = [CALayer layer];
    self.wellLayer.cornerRadius = 12.0;
    self.wellLayer.masksToBounds = YES;
    [self.layer addSublayer:self.wellLayer];

    self.thermalSheen = [CALayer layer];
    self.thermalSheen.frame = FBGlowFrame;
    CALayer *mask = [CALayer layer];
    mask.frame = self.thermalSheen.bounds;
    mask.contentsScale = FBGlowScale;
    self.thermalSheen.mask = mask;
    [self.wellLayer addSublayer:self.thermalSheen];

    _outgoing = [CALayer layer];
    [self.wellLayer addSublayer:_outgoing];
    self.motesLayer = [CALayer layer];
    [self.wellLayer addSublayer:self.motesLayer];

    self.chassisLayer = [CALayer layer];
    [self.wellLayer addSublayer:self.chassisLayer];
    [self fbLayoutLayers];
}

- (void)fbLayoutLayers {
    const CGRect canvas = CGRectMake(0, 0, FBStageWidth, FBStageHeight);
    self.layer.bounds = canvas;
    const CGFloat dx = MAX(0.0, (self.bounds.size.width - FBStageWidth) * 0.5);
    const CGFloat dy = MAX(0.0, (self.bounds.size.height - FBStageHeight) * 0.5);
    const CGRect stage = CGRectOffset(canvas, dx, dy);
    self.wellLayer.frame = stage;
    const CGPoint ventAnchor = CGPointMake(FBVentX / FBStageWidth, FBVentY / FBStageHeight);
    _outgoing.frame = self.wellLayer.bounds;
    self.motesLayer.bounds = self.wellLayer.bounds;
    self.motesLayer.anchorPoint = ventAnchor;
    self.motesLayer.position = CGPointMake(FBVentX, FBVentY);
    self.chassisLayer.frame = self.wellLayer.bounds;
}

- (void)updateTemperature:(double)celsius
                       rpm:(double)rpm
                    surge:(BOOL)surge
                      dark:(BOOL)dark
                  animated:(BOOL)animated {
    const BOOL hasTemperature = isfinite(celsius);
    const BOOL hasAir = hasTemperature && isfinite(rpm) && rpm > 0.0;
    // A few RPM of noise around the boundary must not reverse a running ramp.
    BOOL wasFast = self.lastVisualKey != NSIntegerMin && (self.lastVisualKey & FBSurge);
    const BOOL visualSurge = hasAir && (surge || rpm >= (wasFast ? 3100.0 : 3200.0));
    const BOOL visualCruise = hasAir && !visualSurge && celsius <= 46.0;
    // Use the raw sensor sample. Only the endpoints are clamped.
    const CGFloat mix = hasTemperature ? fmin(1, fmax(0, (celsius - 35.0) / 15.0)) : 0;
    const FBMotion motion = (hasAir ? FBHasAir : 0) | (visualSurge ? FBSurge : 0)
        | (visualCruise ? FBCruise : 0) | (animated ? FBAnimated : 0);
    const NSInteger visualKey = (dark ? 1 : 0) | motion | (hasTemperature ? FBHasTemperature : 0);
    // A cached pattern contains animation templates. Rebuild those when
    // the popover switches displays or the current display mode changes.
    CAFrameRateRange range = animated ? FBRefreshForView(self) : _refreshRange;
    const BOOL rateChanged = !CAFrameRateRangeIsEqualToRange(range, _refreshRange);
    if (rateChanged) {
        _refreshRange = range;
        for (int i = 0; i < 3; i++) _patterns[i] = nil;
    } else if (visualKey == self.lastVisualKey && mix == _airMix) {
        return;
    }
    const NSInteger priorVisualKey = self.lastVisualKey;
    const BOOL motionChanged = rateChanged || priorVisualKey == NSIntegerMin ||
        (priorVisualKey & (FBHasAir | FBSurge | FBCruise | FBAnimated)) != motion;
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    // Capture the presented color before an RPM change detaches the old motes.
    CAShapeLayer *first = _attached.particles.firstObject;
    id previousTint = nil;
    if (first && hasAir && animated && !rateChanged && _chassisDark == dark &&
        priorVisualKey != NSIntegerMin && (priorVisualKey & FBAnimated) &&
        fabs(mix - _airMix) >= 1.0 / 255) {
        previousTint = (__bridge id)(first.presentationLayer.fillColor ?: first.fillColor);
    }
    BOOL transition = motionChanged && animated && hasAir && _attached && !rateChanged &&
        priorVisualKey != NSIntegerMin && (priorVisualKey & FBAnimated);
    if (motionChanged && !transition) [self fbRemoveAnimations];
    BOOL chassisChanged = !_chassisBuilt || _chassisDark != dark;
    if (chassisChanged) {
        // A tint still fading from the other appearance would flash on the new background.
        if (!motionChanged || transition) {
            [_thermalSheen removeAllAnimations];
            for (CALayer *stream in @[_motesLayer, _outgoing])
                for (CALayer *mote in stream.sublayers) [mote removeAnimationForKey:@"fanbar.airflow.tint"];
        }
        [self fbApplyPaletteDark:dark];
        [self fbBuildChassisDark:dark];
        _chassisDark = dark;
        _chassisBuilt = YES;
    }
    if (!hasAir && _attached) {
        _motesLayer.sublayers = nil;
        _attached = nil;
    }
    if (hasAir && motionChanged) {
        [self fbAttachAirWithSurge:visualSurge cruise:visualCruise animated:animated
                       transition:transition];
    }
    if (hasTemperature) {
        if (!hasAir && !_restingCoverage) _restingCoverage = HingeCoverage(NULL, 0, 0);
        id coverage = hasAir ? _attached.coverage : _restingCoverage;
        if (_thermalSheen.mask.contents != coverage) _thermalSheen.mask.contents = coverage;
        _thermalSheen.hidden = !coverage;
        [self fbTintAir:mix dark:dark fromColor:previousTint];
    } else {
        _thermalSheen.opacity = 0;
    }
    _airMix = mix;
    self.lastVisualKey = visualKey;
    [CATransaction commit];
}

- (void)fbShowStill {
    for (NSUInteger i = 0; i < _attached.particles.count; i++) {
        CAAnimationGroup *flight = _attached.flights[i];
        CAKeyframeAnimation *fade = (id)flight.animations.lastObject;
        double phase = flight.timeOffset / flight.duration;
        _attached.particles[i].opacity = [fade.values[1] floatValue] * fmin(1, (1 - phase) * 2.5);
    }
}

- (void)stopAnimations {
    [CATransaction begin];
    [CATransaction setDisableActions:YES];
    [self fbRemoveAnimations];
    [self fbShowStill];
    [CATransaction commit];
    // A close/reopen needs to restore its CA animations even when telemetry did
    // not change while the popover was hidden.
    self.lastVisualKey = NSIntegerMin;
}

- (void)fbRemoveAnimations {
    for (CALayer *tail in _outgoing.sublayers) [tail removeAllAnimations];
    _outgoing.sublayers = nil;
    [_thermalSheen.mask removeAllAnimations];
    [_thermalSheen removeAllAnimations];
    [_motesLayer removeAllAnimations];
    for (CALayer *mote in _attached.particles) [mote removeAllAnimations];
}

- (void)fbApplyPaletteDark:(BOOL)dark {
    NSColor *well = dark ? [NSColor colorWithSRGBRed:0x17 / 255.0 green:0x15 / 255.0 blue:0x13 / 255.0 alpha:1.0]
                         : [NSColor colorWithSRGBRed:0xED / 255.0 green:0xE9 / 255.0 blue:0xE2 / 255.0 alpha:1.0];
    self.wellLayer.backgroundColor = well.CGColor;
    self.wellLayer.borderWidth = 0.5;
    self.wellLayer.borderColor = (dark ? [NSColor colorWithWhite:1.0 alpha:0.07] : [NSColor colorWithWhite:0.0 alpha:0.045]).CGColor;
}

- (void)fbBuildChassisDark:(BOOL)dark {
    [self fbClearLayer:self.chassisLayer];
    const NSColor *metal = dark
        ? [NSColor colorWithSRGBRed:0xBD / 255.0 green:0xB6 / 255.0 blue:0xAC / 255.0 alpha:0.82]
        : [NSColor colorWithSRGBRed:0x5A / 255.0 green:0x54 / 255.0 blue:0x4C / 255.0 alpha:0.82];
    const NSColor *shadow = dark ? [NSColor colorWithWhite:0.0 alpha:0.66] : [NSColor colorWithWhite:0.0 alpha:0.30];
    const NSColor *line = dark ? [NSColor colorWithWhite:0.95 alpha:0.24] : [NSColor colorWithWhite:0.13 alpha:0.22];
    const NSColor *sheen = dark ? [NSColor colorWithSRGBRed:0.61 green:0.57 blue:0.51 alpha:0.35] : [NSColor colorWithSRGBRed:0.73 green:0.69 blue:0.63 alpha:0.43];

    // The rear-only stage remains below the chassis. These paths are derived
    // from the supplied A2442 252×92 mm-proportion SVG, centered by 4 pt.
    CGMutablePathRef base = CGPathCreateMutable();
    CGPathMoveToPoint(base, NULL, 128.13, 82.49);
    CGPathAddLineToPoint(base, NULL, 202.84, 82.49);
    CGPathAddQuadCurveToPoint(base, NULL, 203.34, 82.49, 203.34, 83.09);
    CGPathAddLineToPoint(base, NULL, 203.34, 84.59);
    CGPathAddQuadCurveToPoint(base, NULL, 203.34, 85.49, 201.94, 85.49);
    CGPathAddLineToPoint(base, NULL, 129.53, 85.49);
    CGPathAddQuadCurveToPoint(base, NULL, 128.13, 85.49, 128.13, 84.59);
    CGPathCloseSubpath(base);
    [self fbAddPath:base fill:metal.CGColor stroke:nil width:0 to:self.chassisLayer];
    CGPathRelease(base);

    CAShapeLayer *baseSheen = [CAShapeLayer layer];
    CGPathRef baseSheenPath = [self fbLinePathFrom:CGPointMake(129.13, 82.68) to:CGPointMake(202.14, 82.68)];
    baseSheen.path = baseSheenPath;
    CGPathRelease(baseSheenPath);
    baseSheen.strokeColor = sheen.CGColor;
    baseSheen.lineWidth = 0.7;
    baseSheen.lineCap = kCALineCapRound;
    [self.chassisLayer addSublayer:baseSheen];

    CGMutablePathRef lid = CGPathCreateMutable();
    CGPathMoveToPoint(lid, NULL, 128.93, 82.59);
    CGPathAddLineToPoint(lid, NULL, 109.46, 9.95);
    CGPathAddQuadCurveToPoint(lid, NULL, 110.07, 9.37, 110.88, 9.57);
    CGPathAddLineToPoint(lid, NULL, 130.34, 82.21);
    CGPathCloseSubpath(lid);
    [self fbAddPath:lid fill:metal.CGColor stroke:line.CGColor width:0.45 to:self.chassisLayer];
    CGPathRelease(lid);

    CAShapeLayer *glassLine = [CAShapeLayer layer];
    CGPathRef glassPath = [self fbLinePathFrom:CGPointMake(129.56, 79.32) to:CGPointMake(111.39, 11.50)];
    glassLine.path = glassPath;
    CGPathRelease(glassPath);
    glassLine.strokeColor = line.CGColor;
    glassLine.opacity = 0.55;
    glassLine.lineWidth = 0.6;
    glassLine.lineCap = kCALineCapRound;
    [self.chassisLayer addSublayer:glassLine];

    CAShapeLayer *hinge = [CAShapeLayer layer];
    CGPathRef hingePath = [self fbCirclePathAt:CGPointMake(129.63, 82.59) radius:1.45];
    hinge.path = hingePath;
    CGPathRelease(hingePath);
    hinge.fillColor = shadow.CGColor;
    [self.chassisLayer addSublayer:hinge];
    [self fbAddRoundedRect:CGRectMake(135.63, 85.39, 8.5, 0.71) radius:0.3 fill:shadow.CGColor to:self.chassisLayer];
    [self fbAddRoundedRect:CGRectMake(187.34, 85.39, 8.5, 0.71) radius:0.3 fill:shadow.CGColor to:self.chassisLayer];
    [self fbAddRoundedRect:CGRectMake(202.14, 82.44, 1.2, 0.85) radius:0.3 fill:[shadow colorWithAlphaComponent:0.38].CGColor to:self.chassisLayer];
}

- (void)fbTintAir:(CGFloat)mix dark:(BOOL)dark fromColor:(id)previous {
    NSColor *air = AirColor(dark, mix);
    CGColorRef tint = air.CGColor;
    float strength = (.052 + .09 * mix) * (_attached ? 1.0 : .40);
    CABasicAnimation *blend = nil;
    if (previous) {
        blend = [CABasicAnimation animationWithKeyPath:@"backgroundColor"];
        blend.preferredFrameRateRange = _refreshRange;
        blend.duration = .65;
        blend.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
        blend.fromValue = previous;
        blend.toValue = (__bridge id)tint;
        [_thermalSheen addAnimation:blend forKey:@"fanbar.airflow.tint"];
        CABasicAnimation *fade = [blend copy];
        fade.keyPath = @"opacity";
        fade.fromValue = @((_thermalSheen.presentationLayer ?: _thermalSheen).opacity);
        fade.toValue = @(strength);
        [_thermalSheen addAnimation:fade forKey:@"fanbar.airflow.light"];
        blend.keyPath = @"fillColor";
    }
    _thermalSheen.backgroundColor = tint;
    _thermalSheen.opacity = strength;
    for (CALayer *stream in @[_motesLayer, _outgoing]) {
        for (CAShapeLayer *mote in stream.sublayers) {
            mote.fillColor = tint;
            if (blend) [mote addAnimation:blend forKey:@"fanbar.airflow.tint"];
        }
    }
}

// Stop emitting from the old stream. Each airborne mote keeps its own
// cubic, phase, radius and velocity until its natural fade. A finite copy
// frees the cached emitter immediately, even on a quick reverse selection.
- (void)fbFinishFlightsAtTime:(double)now elapsed:(double)elapsed rate:(double)rate {
    NSMutableArray<CALayer *> *tails = [NSMutableArray array];
    [CATransaction begin];
    [CATransaction setCompletionBlock:^{
        for (CALayer *tail in tails) [tail removeFromSuperlayer];
    }];
    for (NSUInteger i = 0; i < _attached.particles.count; i++) {
        CAAnimationGroup *flight = _attached.flights[i];
        double age = elapsed + flight.timeOffset - (_wind.duration ? flight.duration : 0);
        if (age < 0) continue; // not emitted yet
        age = fmod(age, flight.duration);
        CAShapeLayer *source = _attached.particles[i];
        CAShapeLayer *tail = [CAShapeLayer layer];
        tail.path = source.path;
        tail.fillColor = source.fillColor;
        tail.opacity = 0;
        [_outgoing addSublayer:tail];
        CAAnimationGroup *last = [flight copy];
        last.repeatCount = 0;
        last.timeOffset = 0;
        last.beginTime = now - age / rate;
        last.speed = rate;
        [tails addObject:tail];
        [tail addAnimation:last forKey:@"fanbar.airflow.last"];
    }
    [CATransaction commit];
}

// Start at the vent. Warp the flight's local clock, including its opacity
// envelope, then hand off at matching phase and velocity to the normal loop.
- (void)fbEmit:(CAAnimationGroup *)flight on:(CAShapeLayer *)mote {
    double delay = flight.duration - flight.timeOffset;
    double mean = (_wind.initialRate + 1) * .5;
    double age = _wind.duration * mean - delay;
    if (age > 0) {
        CAAnimationGroup *launch = [flight copy];
        launch.beginTime = delay / mean;
        launch.timeOffset = 0;
        launch.speed = mean;
        CAAnimationGroup *ramp = [CAAnimationGroup animation];
        ramp.preferredFrameRateRange = _refreshRange;
        ramp.beginTime = _wind.start;
        ramp.duration = _wind.duration;
        ramp.timingFunction = WindTiming(_wind.initialRate);
        ramp.animations = @[launch];
        [mote addAnimation:ramp forKey:@"fanbar.airflow.spin"];
    }
    CAAnimationGroup *loop = [flight copy];
    loop.beginTime = _wind.start + _wind.duration + fmax(0, -age);
    loop.timeOffset = fmod(fmax(0, age), flight.duration);
    [mote addAnimation:loop forKey:@"fanbar.airflow.mote"];
}

- (void)fbAttachAirWithSurge:(BOOL)surgeState cruise:(BOOL)cruise animated:(BOOL)animated
                  transition:(BOOL)transition {
    const CGFloat reach = surgeState ? 1.0 : (cruise ? 0.56 : 0.48);
    NSUInteger index = surgeState ? 2 : cruise ? 0 : 1;
    FBAirPattern *art = _patterns[index];
    if (!art) {
        art = [self fbPatternWithSurge:surgeState cruise:cruise reach:reach];
        _patterns[index] = art;
    }
    double now = [_motesLayer convertTime:CACurrentMediaTime() fromLayer:nil];
    FBWindClock next = {now, 0, 1};
    if (transition) {
        double rate;
        double elapsed = WindTime(_wind, now, &rate);
        next.initialRate = rate * _attached.speed / art.speed;
        next.duration = next.initialRate < 1 ? .95 : 1.15;
        [self fbFinishFlightsAtTime:now elapsed:elapsed rate:rate];
        for (CALayer *dot in _attached.particles) [dot removeAllAnimations];
        CALayer *mask = _thermalSheen.mask;
        if (mask.contents && art.coverage) {
            CABasicAnimation *diffuse = [CABasicAnimation animationWithKeyPath:@"contents"];
            diffuse.preferredFrameRateRange = _refreshRange;
            diffuse.fromValue = mask.contents;
            diffuse.toValue = art.coverage;
            diffuse.beginTime = now;
            diffuse.duration = next.duration;
            diffuse.timingFunction = [CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseInEaseOut];
            [mask addAnimation:diffuse forKey:@"fanbar.airflow.reach"];
        }
    }
    _wind = next;
    if (_attached != art) {
        _attached = art;
        _motesLayer.sublayers = art.particles;
    }
    if (!animated) {
        [self fbShowStill];
        return;
    }
    for (NSUInteger i=0; i<art.particles.count; i++) {
        CAShapeLayer *mote = art.particles[i];
        CAAnimationGroup *flight = art.flights[i];
        mote.opacity = 0; // Invisible until its first emission.
        if (transition) {
            [self fbEmit:flight on:mote];
        } else {
            flight.beginTime = now;
            [mote addAnimation:flight forKey:@"fanbar.airflow.mote"];
        }
    }
}

- (FBAirPattern *)fbPatternWithSurge:(BOOL)surge cruise:(BOOL)cruise reach:(CGFloat)reach {
    // Each speed emits continuously. Bounded jitter within each interval
    // prevents a procession of identical dots, without long gaps at the vent.
    const CGFloat periods[] = {.89, 1.067, 1.23};
    const NSInteger slots = surge ? 16 : cruise ? 10 : 8;
    const NSInteger count = slots * (cruise ? 2 : 3);
    FBFlightPath paths[count];
    const CFTimeInterval baseDuration = surge ? 1.12 : cruise ? 2.06 : 2.45;
    NSMutableArray *particles = [NSMutableArray arrayWithCapacity:count];
    NSMutableArray *flights = [NSMutableArray arrayWithCapacity:count];
    CAMediaTimingFunction *drift = [CAMediaTimingFunction functionWithControlPoints:.25 :.36 :.62 :.84];
    for (NSInteger i=0; i<count; i++) {
        const NSInteger band = i / slots;
        const CGFloat jitter = .18 * sin(i * 2.32 + .5);
        const CGFloat phase = fmod((i % slots + .21 + band * .31 + jitter) / slots, 1);
        const CGFloat lift = fmod(.41 + i * .414214, 1);
        const CGFloat bend = sin(2.65 * i + .5);
        const CGFloat eddy = cos(1.47 * i + .8);
        const CGFloat depth = fmod(.69 + i * .56984, 1);
        const CGFloat radius = .62 + .84 * depth * depth;
        const CGFloat strength = .53 + .39 * depth;
        const CFTimeInterval duration = baseDuration * periods[band];
        FBFlightPath path = FlightPath(reach, lift, bend, eddy);
        paths[i] = path;
        CAShapeLayer *mote = [CAShapeLayer layer];
        CGPathRef circle = [self fbCirclePathAt:CGPointZero radius:radius];
        mote.path = circle;
        CGPathRelease(circle);
        mote.position = FlightPoint(path, .03 + .88 * phase);
        [particles addObject:mote];

        CAKeyframeAnimation *position = [CAKeyframeAnimation animationWithKeyPath:@"position"];
        position.preferredFrameRateRange = _refreshRange;
        CGMutablePathRef arc = CGPathCreateMutable();
        const CGPoint *p = path.p;
        CGPathMoveToPoint(arc, NULL, p[0].x, p[0].y);
        for (int j = 1; j <= 4; j += 3) {
            CGPathAddCurveToPoint(arc, NULL, p[j].x, p[j].y, p[j+1].x, p[j+1].y, p[j+2].x, p[j+2].y);
        }
        position.path = arc;
        CGPathRelease(arc);
        position.duration = duration;
        position.calculationMode = kCAAnimationPaced;
        position.timingFunction = drift;

        CAKeyframeAnimation *fade = [CAKeyframeAnimation animationWithKeyPath:@"opacity"];
        fade.preferredFrameRateRange = _refreshRange;
        fade.values = @[@0, @(strength), @(strength * .90), @(strength * .46), @0];
        fade.keyTimes = @[@0, @.07, @.50, @.76, @1];
        fade.duration = duration;
        CAAnimationGroup *flight = [CAAnimationGroup animation];
        flight.preferredFrameRateRange = _refreshRange;
        flight.animations = @[position, fade];
        flight.duration = duration;
        flight.timeOffset = phase * duration;
        flight.repeatCount = HUGE_VALF;
        [flights addObject:flight];
    }
    FBAirPattern *art = [FBAirPattern new];
    art.speed = reach / baseDuration;
    art.coverage = HingeCoverage(paths, count, reach);
    art.particles = particles;
    art.flights = flights;
    return art;
}

- (void)fbClearLayer:(CALayer *)layer {
    for (CALayer *child in layer.sublayers.copy ?: @[]) {
        [child removeFromSuperlayer];
    }
}

- (void)fbAddPath:(CGPathRef)path fill:(CGColorRef)fill stroke:(CGColorRef)stroke width:(CGFloat)width to:(CALayer *)parent {
    CAShapeLayer *shape = [CAShapeLayer layer];
    shape.path = path;
    shape.fillColor = fill;
    shape.strokeColor = stroke;
    shape.lineWidth = width;
    [parent addSublayer:shape];
}

- (void)fbAddRoundedRect:(CGRect)rect radius:(CGFloat)radius fill:(CGColorRef)fill to:(CALayer *)parent {
    CAShapeLayer *shape = [CAShapeLayer layer];
    CGPathRef path = [self fbRoundedRectPath:rect radius:radius];
    shape.path = path;
    CGPathRelease(path);
    shape.fillColor = fill;
    [parent addSublayer:shape];
}

- (CGPathRef)fbLinePathFrom:(CGPoint)a to:(CGPoint)b CF_RETURNS_RETAINED {
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathMoveToPoint(path, NULL, a.x, a.y);
    CGPathAddLineToPoint(path, NULL, b.x, b.y);
    return path;
}

- (CGPathRef)fbCirclePathAt:(CGPoint)center radius:(CGFloat)radius CF_RETURNS_RETAINED {
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathAddEllipseInRect(path, NULL, CGRectMake(center.x - radius, center.y - radius, radius * 2.0, radius * 2.0));
    return path;
}

- (CGPathRef)fbRoundedRectPath:(CGRect)rect radius:(CGFloat)radius CF_RETURNS_RETAINED {
    const CGFloat r = MIN(radius, MIN(CGRectGetWidth(rect), CGRectGetHeight(rect)) * 0.5);
    CGMutablePathRef path = CGPathCreateMutable();
    CGPathMoveToPoint(path, NULL, CGRectGetMinX(rect) + r, CGRectGetMinY(rect));
    CGPathAddLineToPoint(path, NULL, CGRectGetMaxX(rect) - r, CGRectGetMinY(rect));
    CGPathAddArc(path, NULL, CGRectGetMaxX(rect) - r, CGRectGetMinY(rect) + r, r, -M_PI_2, 0.0, false);
    CGPathAddLineToPoint(path, NULL, CGRectGetMaxX(rect), CGRectGetMaxY(rect) - r);
    CGPathAddArc(path, NULL, CGRectGetMaxX(rect) - r, CGRectGetMaxY(rect) - r, r, 0.0, M_PI_2, false);
    CGPathAddLineToPoint(path, NULL, CGRectGetMinX(rect) + r, CGRectGetMaxY(rect));
    CGPathAddArc(path, NULL, CGRectGetMinX(rect) + r, CGRectGetMaxY(rect) - r, r, M_PI_2, M_PI, false);
    CGPathAddLineToPoint(path, NULL, CGRectGetMinX(rect), CGRectGetMinY(rect) + r);
    CGPathAddArc(path, NULL, CGRectGetMinX(rect) + r, CGRectGetMinY(rect) + r, r, M_PI, M_PI * 1.5, false);
    CGPathCloseSubpath(path);
    return path;
}

@end
