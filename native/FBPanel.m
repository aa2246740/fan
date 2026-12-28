#import "FBPanel.h"
#import "FBStage.h"
#import "FBRefresh.h"
#import <QuartzCore/QuartzCore.h>
#import <CoreText/CoreText.h>

// Respect per-app language preferences. FAN_LANGUAGE is a process-only
// override for the command-line UI and the two native rendering test runs.
bool FBPrefersChinese(void) {
    static dispatch_once_t once;
    static bool chinese;
    dispatch_once(&once, ^{
        NSString *language = NSProcessInfo.processInfo.environment[@"FAN_LANGUAGE"];
        if (![language isEqualToString:@"en"] && ![language isEqualToString:@"zh"])
            language = NSLocale.preferredLanguages.firstObject;
        NSString *code = [NSLocale componentsFromLocaleIdentifier:language ?: @"en"][NSLocaleLanguageCode];
        chinese = [code isEqualToString:@"zh"];
    });
    return chinese;
}

static NSString *Localized(NSString *zh, NSString *en) {
    return FBPrefersChinese() ? zh : en;
}

// The visual coordinate system is the 300 x 328 pt v5 board. All child
// controls use flipped coordinates, with the origin at the top left.
static NSColor *RGB(unsigned rgb) {
    return [NSColor colorWithSRGBRed:((rgb >> 16) & 255) / 255.
                               green:((rgb >> 8) & 255) / 255.
                                blue:(rgb & 255) / 255. alpha:1];
}
typedef struct {
    unsigned surface, raised, well, track, edge, ink, secondary, tertiary;
    unsigned cool, warm, ember, unlit, pill;
} Palette;
static const Palette Light = {
    0xF6F3EE,0xFCFAF7,0xEDE9E2,0xE6E1D9,0xDDD7CD,0x23201C,0x5A544C,0x666057,
    0x4A5D6B,0x8A5316,0x8C3A24,0xC3BEB7,0xFCFAF7
};
static const Palette Dark = {
    0x1E1C1A,0x282523,0x171513,0x2C2926,0x3A3632,0xF3EFE9,0xBDB6AC,0xA39C92,
    0xA9BCC9,0xE3A857,0xEE7A5C,0x4A453F,0x383532
};

static BOOL IsDark(NSView *view) {
    return [[view.effectiveAppearance bestMatchFromAppearancesWithNames:
        @[NSAppearanceNameAqua,NSAppearanceNameDarkAqua]] isEqual:NSAppearanceNameDarkAqua];
}

static double Constrain(double x, double lo, double hi) { return fmin(hi, fmax(lo, x)); }
// Cooling uses the left end of the scale (COOL_THRESHOLD in panel.rs).
static const double CoolingPreset = 42;
static double HalfDegree(double x) { return round(Constrain(x,CoolingPreset,50)*2)/2; }
static CGFloat AxisX(double c) { return Constrain(8 + (c - CoolingPreset) * 30.5, 8, 252); }
static unsigned HeatColor(Palette p, double c) {
    return c >= 50 ? p.ember : c >= 47 ? p.warm : p.cool;
}
static int WindCount(double rpm) {
    if (!isfinite(rpm) || rpm <= 0) return 0;
    return 1 + (rpm >= 2180) + (rpm >= 2650) + (rpm >= 3300) + (rpm >= 4100);
}
static BOOL Motion(void) { return !NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion; }

// Resolve by bundled URL, without installing fonts or relying on another
// application's registered family names. Use the system equivalents for CLI UI.
static NSFont *Face(NSString *name, CGFloat size, NSFontWeight fallback) {
    static NSMutableDictionary<NSString *,NSFont *> *cache;
    if (!cache) cache = [NSMutableDictionary new];
    NSString *key = [name stringByAppendingFormat:@"-%g",size];
    if (cache[key]) return cache[key];
    NSURL *url = [NSBundle.mainBundle URLForResource:name withExtension:@"ttf" subdirectory:@"Fonts"];
    NSFont *font = nil;
    if (url) {
        CGDataProviderRef provider = CGDataProviderCreateWithURL((__bridge CFURLRef)url);
        CGFontRef cg = provider ? CGFontCreateWithDataProvider(provider) : NULL;
        if (cg) {
            NSFontDescriptor *desc = nil;
            if ([name hasPrefix:@"FanBarGeist"]) {
                desc = [NSFontDescriptor fontDescriptorWithFontAttributes:@{
                    NSFontFeatureSettingsAttribute: @[@{
                        NSFontFeatureTypeIdentifierKey: @(kNumberSpacingType),
                        NSFontFeatureSelectorIdentifierKey: @(kMonospacedNumbersSelector)
                    }]
                }];
            }
            font = CFBridgingRelease(CTFontCreateWithGraphicsFont(cg, size, NULL, (__bridge CTFontDescriptorRef)desc));
        }
        if (cg) CGFontRelease(cg);
        if (provider) CGDataProviderRelease(provider);
    }
    if (!font) font = [NSFont monospacedDigitSystemFontOfSize:size weight:fallback];
    cache[key] = font;
    return font;
}
static NSFont *Digits(CGFloat size) {
    return size > 30 ? Face(@"FanBarGeist-Light",size,NSFontWeightLight)
                     : Face(@"FanBarGeist-Medium",size,NSFontWeightMedium);
}
static NSFont *PanelFont(CGFloat size, BOOL emphasis) {
    if (!FBPrefersChinese()) return [NSFont systemFontOfSize:size weight:emphasis?NSFontWeightMedium:NSFontWeightRegular];
    return emphasis ? Face(@"FanBarNotoSansSC-Medium",size,NSFontWeightMedium)
                    : Face(@"FanBarNotoSansSC-Regular",size,NSFontWeightRegular);
}
static NSAttributedString *Label(NSString *s, NSFont *font, unsigned color) {
    return [[NSAttributedString alloc] initWithString:s attributes:
        @{NSFontAttributeName:font,NSForegroundColorAttributeName:RGB(color)}];
}
static void DrawLabel(NSAttributedString *s, CGFloat x, CGFloat y, CGFloat anchor) {
    [s drawAtPoint:NSMakePoint(x - s.size.width * anchor, y - s.size.height * .5)];
}
static void RoundRect(NSRect rect, CGFloat radius, unsigned fill, unsigned edge) {
    NSBezierPath *path = [NSBezierPath bezierPathWithRoundedRect:rect xRadius:radius yRadius:radius];
    [RGB(fill) setFill]; [path fill];
    if (edge) {
        path = [NSBezierPath bezierPathWithRoundedRect:NSInsetRect(rect,.5,.5)
                                                xRadius:radius-.5 yRadius:radius-.5];
        [RGB(edge) setStroke]; path.lineWidth = 1; [path stroke];
    }
}
static NSString *RPMText(double value) {
    if (!isfinite(value)) return @"— RPM";
    int n = (int)round(Constrain(value,0,999999));
    return n >= 1000 ? [NSString stringWithFormat:@"%d,%03d RPM",n/1000,n%1000]
                     : [NSString stringWithFormat:@"%d RPM",n];
}

@class FBScale;
@interface FBPanel ()
@property(nonatomic,weak) NSPopover *popover;
@property(nonatomic,strong) FBStage *stage;
@property(nonatomic,strong) FBScale *scale;
@property(nonatomic,strong) NSTextField *autoLabel;
@property(nonatomic,strong) NSButton *automatic, *cooling, *custom;
@property(nonatomic,strong) CALayer *pill;
@property(nonatomic) FBReading reading;
@property(nonatomic) BOOL pending, visible, dark;
@property(nonatomic) FBMode pendingMode;
@property(nonatomic) double pendingThreshold;
- (void)request:(FBPanelAction)action threshold:(double)t;
- (void)showCustomValue:(double)value selected:(BOOL)selected;
- (void)redraw:(BOOL)animated;
@end

// A single, short animation after mouse-up. All telemetry, hit testing and
// accessibility values use the committed threshold even as the thumb settles.
@interface FBSnap : NSAnimation
@property(nonatomic,weak) FBScale *scale;
@property(nonatomic) CGFloat offset;
@end

@interface FBScale : NSView
@property(nonatomic,weak) FBPanel *panel;
@property(nonatomic) double value, temperature;
@property(nonatomic) BOOL active, tracking, enabled, keyboardFocus;
@property(nonatomic,strong) FBSnap *snap;
@property(nonatomic) CGFloat visualOffset;
- (void)stopSnap;
@end

@implementation FBSnap
- (void)setCurrentProgress:(NSAnimationProgress)progress {
    [super setCurrentProgress:progress];
    // Invert the x component of cubic-bezier(.2,.8,.2,1).
    double lo=0, hi=1;
    for (int i=0;i<12;i++) {
        double t=(lo+hi)/2;
        if (.6*t*(1-t)+t*t*t < progress) lo=t; else hi=t;
    }
    double u=1-hi;
    self.scale.visualOffset = self.offset*(u*u*u+.6*hi*u*u);
    [self.scale setNeedsDisplayInRect:NSMakeRect(0,0,260,34)];
}
@end

static int LabelIndex(double value) { return value<44 ? 0 : value>48 ? 2 : 1; }

// Only two palettes, three labels and two weights. No unbounded reading cache.
static NSAttributedString *ScaleMark(BOOL dark, int index, BOOL selected) {
    static NSAttributedString *marks[2][3][2];
    NSAttributedString *mark = marks[!!dark][index][!!selected];
    if (!mark) {
        Palette p=dark?Dark:Light;
        unsigned color=selected?p.secondary:p.tertiary;
        NSString *text=index==0?@"42°":index==1?@"46°":@"50°";
        NSMutableAttributedString *label=[Label(text,Digits(10),color) mutableCopy];
        if (!index) [label appendAttributedString:Label(Localized(@" 更凉",@" Cooler"),PanelFont(10,selected),color)];
        if (index==2) [label insertAttributedString:Label(Localized(@"更静 ",@"Quieter "),PanelFont(10,selected),color) atIndex:0];
        mark = marks[!!dark][index][!!selected] = [label copy];
    }
    return mark;
}

@implementation FBScale
- (void)setTracking:(BOOL)tracking {
    if (_tracking==tracking) return;
    _tracking=tracking;
    [self setNeedsDisplayInRect:NSMakeRect(0,0,260,34)];
}
- (void)stopSnap {
    [_snap stopAnimation];
    _snap=nil;
    if (_visualOffset!=0) self.needsDisplay=YES;
    _visualOffset=0;
}
- (BOOL)isFlipped { return YES; }
- (BOOL)acceptsFirstResponder { return self.enabled; }
- (BOOL)acceptsFirstMouse:(NSEvent *)event { return YES; }
- (BOOL)isAccessibilityElement { return !self.hidden; }
- (NSString *)accessibilityRole { return NSAccessibilitySliderRole; }
- (NSString *)accessibilityLabel {
    return _active ? Localized(@"自定出风口温标，向左更凉，向右更静",@"Custom exhaust setting. Left for cooler, right for quieter.") : Localized(@"酷冷预设，调整后启用自定",@"Cool preset. Adjust to switch to Custom.");
}
- (id)accessibilityValue { return @(self.value); }
- (id)accessibilityMinValue { return @42; }
- (id)accessibilityMaxValue { return @50; }
- (BOOL)isAccessibilityEnabled { return self.enabled; }
- (BOOL)accessibilityPerformIncrement { return [self step:.5]; }
- (BOOL)accessibilityPerformDecrement { return [self step:-.5]; }
- (void)setAccessibilityValue:(id)value {
    if (self.enabled && !self.tracking && [value respondsToSelector:@selector(doubleValue)]) {
        double t=[value doubleValue];
        if (isfinite(t)) [self.panel request:FBEditCustom threshold:HalfDegree(t)];
    }
}
// Pointer focus must not restyle the entire scale. Show a local cue only
// while navigating by keyboard, including when Tab comes from another control.
- (void)setKeyboardFocus:(BOOL)focus {
    if (_keyboardFocus==focus) return;
    _keyboardFocus=focus;
    self.needsDisplay=YES;
}
- (BOOL)becomeFirstResponder {
    if (![super becomeFirstResponder]) return NO;
    self.keyboardFocus = self.window.keyViewSelectionDirection != NSDirectSelection ||
                         NSApp.currentEvent.type == NSEventTypeKeyDown;
    return YES;
}
- (BOOL)resignFirstResponder {
    if (![super resignFirstResponder]) return NO;
    self.keyboardFocus=NO;
    return YES;
}
- (void)resetCursorRects {
    [super resetCursorRects];
    if (self.enabled) [self addCursorRect:self.bounds cursor:NSCursor.resizeLeftRightCursor];
}
- (BOOL)step:(double)delta {
    if (!self.enabled || self.tracking) return NO;
    [self.panel request:FBEditCustom threshold:HalfDegree(self.value+delta)];
    return YES;
}
- (void)keyDown:(NSEvent *)event {
    self.keyboardFocus=YES;
    switch (event.keyCode) {
        case 53: [self cancelOperation:self]; break;
        case 123: case 125: [self step:-.5]; break;
        case 124: case 126: [self step:.5]; break;
        case 115: [self step:-8]; break;
        case 119: [self step:8]; break;
        default: [super keyDown:event];
    }
}
- (void)preview:(NSEvent *)event {
    CGFloat x = [self convertPoint:event.locationInWindow fromView:nil].x;
    double previous = self.value;
    self.value = Constrain(CoolingPreset + (x - 8)/30.5,CoolingPreset,50);
    // A press on the preset alone must not select Custom or replace its saved value.
    BOOL previewCustom = self.panel.reading.mode!=FBCooling || HalfDegree(self.value)!=CoolingPreset;
    if (self.active!=previewCustom) {
        [self.panel redraw:YES];
        return;
    }
    if (self.active && HalfDegree(previous)!=HalfDegree(self.value))
        [self.panel showCustomValue:self.value selected:YES];
    if (LabelIndex(previous)!=LabelIndex(self.value)) self.needsDisplay=YES;
    else {
        // Include the thumb shadow, thermometer tip and both ends of a
        // changing over-temperature segment, including fractional pixels.
        CGFloat a=AxisX(previous), b=AxisX(self.value);
        CGFloat left=floor(MIN(a,b))-20, right=ceil(MAX(a,b))+20;
        [self setNeedsDisplayInRect:NSMakeRect(left,0,right-left,34)];
    }
}
- (void)mouseDown:(NSEvent *)event {
    if (!self.enabled) return;
    [self stopSnap];
    self.keyboardFocus=NO;
    self.tracking = YES;
    [self preview:event];
    [self.panel redraw:YES];
}
- (void)mouseDragged:(NSEvent *)event {
    if (self.tracking) [self preview:event];
}
- (void)mouseUp:(NSEvent *)event {
    if (!self.tracking) return;
    [self preview:event];
    self.tracking = NO;
    double snapped=HalfDegree(self.value);
    CGFloat offset=AxisX(self.value)-AxisX(snapped);
    [self.panel request:FBEditCustom threshold:snapped];
    if (self.active && Motion() && fabs(offset)>.25 && self.panel.visible) {
        _snap=[[FBSnap alloc] initWithDuration:.32 animationCurve:NSAnimationLinear];
        _snap.scale=self;
        _snap.offset=offset;
        _snap.animationBlockingMode=NSAnimationNonblocking;
        _snap.frameRate=30;
        [_snap startAnimation];
    }
}
- (void)cancelOperation:(id)sender {
    if (self.tracking) { self.tracking = NO; [self.panel redraw:YES]; }
    else [self.panel cancelOperation:sender];
}
- (void)drawRect:(NSRect)dirtyRect {
    BOOL dark = self.panel.dark;
    Palette p = dark ? Dark : Light;
    CGFloat x = AxisX(_value)+_visualOffset, pointer = AxisX(_temperature);
    BOOL measured = isfinite(_temperature) && _temperature>=CoolingPreset;
    BOOL overflow = measured && _temperature > 50;
    BOOL near = fabs(pointer-x) < 12;
    BOOL preset = !_active;
    unsigned heat = HeatColor(p,_temperature);
    RoundRect(NSMakeRect(0,15,260,6),3,p.track,p.edge);
    RoundRect(NSMakeRect(129.5,13,1,10),.5,p.tertiary,0);
    if (!preset && (overflow || (measured && _temperature>_value+.25 && pointer>x+1))) {
        CGFloat end = overflow ? 260 : pointer;
        RoundRect(NSMakeRect(x,15,MAX(4,end-x),6),3,heat,0);
    }
    [NSGraphicsContext saveGraphicsState];
    static NSShadow *shadows[2];
    if (!shadows[!!dark]) {
        NSShadow *shadow = [NSShadow new];
        shadow.shadowOffset = NSMakeSize(0,-1);
        shadow.shadowBlurRadius = 4;
        shadow.shadowColor = [NSColor.blackColor colorWithAlphaComponent:dark?.45:.14];
        shadows[!!dark]=shadow;
    }
    [shadows[!!dark] set];
    RoundRect(NSMakeRect(x-8,10,16,16),8,p.raised,preset?p.cool:p.edge);
    [NSGraphicsContext restoreGraphicsState];
    if (_keyboardFocus && _enabled && !_tracking) {
        NSBezierPath *focus = [NSBezierPath bezierPathWithOvalInRect:NSMakeRect(x-7,11,14,14)];
        focus.lineWidth=2;
        [RGB(p.cool) setStroke];
        [focus stroke];
    }
    if (preset) {
        RoundRect(NSMakeRect(x-3,15,6,6),3,p.cool,0);
    } else if (_tracking) {
        // Only the drag feedback reflects the requested warmth. The large
        // numeral and measured pointer always use actual exhaust temperature.
        [[RGB(p.cool) blendedColorWithFraction:(_value-42)/8 ofColor:RGB(p.ember)] setFill];
        [[NSBezierPath bezierPathWithRoundedRect:NSMakeRect(x-1,15,2,6) xRadius:1 yRadius:1] fill];
    } else {
        RoundRect(NSMakeRect(x-1,15,2,6),1,p.ink,0);
    }
    if (measured && !overflow) {
        NSBezierPath *tip = [NSBezierPath bezierPath];
        [tip moveToPoint:NSMakePoint(pointer-2.4,4.6)];
        [tip lineToPoint:NSMakePoint(pointer+2.4,4.6)];
        [tip lineToPoint:NSMakePoint(pointer,8.4)]; [tip closePath];
        [RGB(heat) setFill]; [tip fill];
        if (!near) RoundRect(NSMakeRect(pointer-1,10,2,14),1,heat,0);
    }
    if ([self needsToDrawRect:NSMakeRect(0,34,260,18)]) {
        for (int i=0;i<3;i++) DrawLabel(ScaleMark(dark,i,LabelIndex(_value)==i),i*130,42,i*.5);
    }
}
@end


@interface FBModeButton : NSButton
@end

@implementation FBModeButton
- (void)mouseDown:(NSEvent *)event {
    FBPanel *panel = (FBPanel *)self.superview;
    if (self.enabled && Motion()) {
        CAKeyframeAnimation *press=[CAKeyframeAnimation animationWithKeyPath:@"transform.scale"];
        press.preferredFrameRateRange = FBRefreshForView(self);
        press.values=@[@1.,@.97,@1.];
        press.duration=.12;
        press.timingFunction=[CAMediaTimingFunction functionWithName:kCAMediaTimingFunctionEaseOut];
        [self.layer addAnimation:press forKey:@"press"];
        if (!panel.pill.hidden && CGRectContainsPoint(panel.pill.frame,NSMakePoint(NSMidX(self.frame),NSMidY(self.frame))))
            [panel.pill addAnimation:press forKey:@"press"];
    }
    [super mouseDown:event];
}
@end

@implementation FBPanel {
    BOOL _painted;
    CFTimeInterval _targetUntil;
    FBMode _shownMode;
    NSString *_shownTag;
    NSInteger _shownRPM, _shownWind;
    double _shownDegrees, _shownThreshold;
    unsigned _shownInk;
    NSAttributedString *_temperatureLabel, *_speedLabel, *_statusLabel;
}
- (BOOL)acceptsFirstResponder { return YES; }
- (void)cancelOperation:(id)sender {
    if (_scale.tracking) [_scale cancelOperation:sender];
    else [_popover performClose:sender];
}
- (void)keyDown:(NSEvent *)event {
    if (event.keyCode==53) [self cancelOperation:self];
    else if (event.keyCode==48 && _scale.enabled && self.window.firstResponder==self) {
        if ([self.window makeFirstResponder:_scale]) _scale.keyboardFocus=YES;
    }
    else [super keyDown:event];
}
- (BOOL)isFlipped { return YES; }
- (instancetype)initWithFrame:(NSRect)frame {
    if (!(self = [super initWithFrame:frame])) return nil;
    self.wantsLayer = YES;
    self.layer.cornerRadius = 22;
    self.layer.cornerCurve = kCACornerCurveContinuous;
    self.layer.masksToBounds = YES;
    self.layer.borderWidth = 1;
    _reading = (FBReading){NAN,NAN,46,FBUnknown,FBUnavailable,false,0};
    _stage = [[FBStage alloc] initWithFrame:NSMakeRect(20,98,260,96)];
    _stage.accessibilityElement = NO;
    [self addSubview:_stage];
    _scale = [[FBScale alloc] initWithFrame:NSMakeRect(20,208,260,52)];
    _scale.panel = self;
    _scale.focusRingType = NSFocusRingTypeNone;
    _scale.toolTip = Localized(@"拖动启用自定，松手保存。按 Esc 取消。",@"Drag to customize. Release to save or press Esc to cancel.");
    [self addSubview:_scale];
    _autoLabel = [NSTextField labelWithString:Localized(@"fan 自动温控",@"Automatic fan control")];
    _autoLabel.font = PanelFont(14,NO);
    _autoLabel.alignment = NSTextAlignmentCenter;
    [_autoLabel sizeToFit];
    CGFloat height = NSHeight(_autoLabel.frame);
    _autoLabel.frame = NSMakeRect(20,NSMidY(_scale.frame)-height/2,260,height);
    [self addSubview:_autoLabel];
    _pill = [CALayer layer];
    _pill.cornerRadius = 15;
    _pill.borderWidth = 1;
    _pill.shadowOffset = CGSizeMake(0,1);
    _pill.shadowRadius = 2;
    [self.layer addSublayer:_pill];
    // The widest English title includes a half degree, e.g. "Custom 48.5°".
    CGFloat coolX = FBPrefersChinese() ? 108 : 99;
    CGFloat customX = FBPrefersChinese() ? 192 : 179;
    _automatic = [self button:Localized(@"自动",@"Auto") x:23 width:coolX-23];
    _cooling = [self button:Localized(@"酷冷",@"Cool") x:coolX width:customX-coolX];
    _custom = [self button:Localized(@"自定",@"Custom") x:customX width:277-customX];
    _pill.frame = _automatic.frame;
    self.focusRingType = NSFocusRingTypeNone;
    self.nextKeyView = _scale;
    _scale.nextKeyView = _automatic;
    _automatic.nextKeyView = _cooling;
    _cooling.nextKeyView = _custom;
    _custom.nextKeyView = _scale;
    self.accessibilityRole = NSAccessibilityGroupRole;
    self.accessibilityElement = YES;
    [self redraw:NO];
    return self;
}

- (NSButton *)button:(NSString *)name x:(CGFloat)x width:(CGFloat)width {
    NSButton *b = [FBModeButton buttonWithTitle:name target:self action:@selector(choose:)];
    b.frame = NSMakeRect(x,275,width,30);
    b.bordered = NO;
    b.wantsLayer = YES;
    b.accessibilityLabel = name;
    b.focusRingType = NSFocusRingTypeExterior;
    [self addSubview:b];
    return b;
}
- (void)choose:(NSButton *)b {
    if (!b.enabled) return;
    _scale.tracking = NO;
    FBPanelAction action = b==_custom ? FBSelectCustom : b==_cooling ? FBSelectCooling : FBSelectAutomatic;
    [self request:action threshold:_reading.threshold];
}
- (void)request:(FBPanelAction)action threshold:(double)t {
    if (!_visible || _pending || _reading.availability!=FBReady || !_action) return;
    FBMode mode;
    switch (action) {
        case FBSelectAutomatic: mode=FBAutomatic; break;
        case FBSelectCooling: mode=FBCooling; break;
        case FBSelectCustom: case FBEditCustom: mode=FBCustom; break;
        default: return;
    }
    [_scale stopSnap];
    if ((mode==_reading.mode && fabs(t-_reading.threshold)<.001) ||
        (action==FBEditCustom && _reading.mode==FBCooling && t==CoolingPreset)) {
        [self redraw:YES]; return;
    }
    _pending = YES;
    _pendingMode = mode;
    _pendingThreshold = t;
    [self redraw:YES];
    _action(action,t);
}
- (void)showReading:(FBReading)reading reply:(BOOL)reply {
    BOOL modeChanged = reading.mode!=_reading.mode;
    // On acknowledgement, start the wind immediately instead of waiting for
    // the next two-second sensor poll. A failed write never predicts a boost.
    if (reply || reading.availability != FBReady || reading.rpm <= 0 || modeChanged) {
        _targetUntil = reply && _pending && _visible && reading.availability == FBReady &&
            reading.rpm > 0 && reading.targetRPM > 0 ? CACurrentMediaTime() + 1.2 : 0;
    }
    _reading = reading;
    if (reply) _pending = NO;
    if (reading.availability!=FBReady || (modeChanged && _scale.tracking)) {
        _scale.tracking = NO;
        _scale.keyboardFocus = NO;
        [_scale stopSnap];
    }
    if (_visible) [self redraw:YES];
}
- (void)setVisible:(BOOL)visible {
    // On first display, rasterize in the actual window's backing space.
    // A panel may also reopen on a display with a different color profile.
    if (visible && !_visible) self.needsDisplay=YES;
    _visible = visible;
    if (visible) {
        [self redraw:NO];
    } else {
        _targetUntil = 0;
        _scale.tracking = NO;
        _scale.keyboardFocus = NO;
        [_scale stopSnap];
        [_automatic.layer removeAnimationForKey:@"press"];
        [_cooling.layer removeAnimationForKey:@"press"];
        [_custom.layer removeAnimationForKey:@"press"];
        [_stage stopAnimations];
        [self.layer removeAllAnimations];
        [_pill removeAllAnimations];
    }
}
- (void)viewDidChangeEffectiveAppearance {
    [super viewDidChangeEffectiveAppearance];
    if (!_visible || !self.stage || IsDark(self)==_dark) return;
    if (Motion()) {
        CATransition *fade = [CATransition animation];
        fade.preferredFrameRateRange = FBRefreshForView(self);
        fade.type = kCATransitionFade;
        fade.duration = .35;
        [self.layer addAnimation:fade forKey:@"appearance"];
    }
    [self redraw:NO];
}
- (void)showCustomValue:(double)value selected:(BOOL)selected {
    _shownThreshold = HalfDegree(value);
    Palette p = _dark ? Dark : Light;
    unsigned color = selected ? p.ink : p.secondary;
    NSMutableAttributedString *title = [Label(Localized(@"自定",@"Custom"),PanelFont(13,selected),color) mutableCopy];
    if (selected) {
        NSString *degrees = [NSString stringWithFormat:@" %g°",_shownThreshold];
        [title appendAttributedString:Label(degrees,Digits(13),color)];
    }
    _custom.attributedTitle = title;
    _custom.accessibilityLabel = selected ? [NSString stringWithFormat:Localized(@"自定 %g 摄氏度",@"Custom %g degrees Celsius"),_shownThreshold] : Localized(@"自定",@"Custom");
    _custom.accessibilityValue = @(selected);
}
- (void)redraw:(BOOL)animated {
    BOOL oldDark = _dark;
    _dark = IsDark(self);
    BOOL paletteChanged = !_painted || oldDark!=_dark;
    Palette p = _dark ? Dark : Light;
    FBMode mode = _reading.availability!=FBReady ? FBUnknown : _pending ? _pendingMode : _reading.mode;
    if (_scale.tracking && (mode!=FBCooling || HalfDegree(_scale.value)!=CoolingPreset))
        mode=FBCustom;
    BOOL custom = mode==FBCustom;
    BOOL ready = _reading.availability==FBReady && !_pending;
    BOOL showScale = custom || mode==FBCooling;
    BOOL canEdit = ready && showScale;
    BOOL motion = _visible && Motion();
    // The reading stores Custom even while a preset is selected.
    double threshold = mode==FBCooling ? CoolingPreset :
        _scale.tracking ? _scale.value : _pending ? _pendingThreshold : _reading.threshold;
    double temp = _reading.temperature;
    BOOL pointerChanged = (isfinite(temp)!=isfinite(_scale.temperature)) ||
        (isfinite(temp) && (AxisX(temp)!=AxisX(_scale.temperature) ||
         (temp>=CoolingPreset)!=(_scale.temperature>=CoolingPreset) ||
         HeatColor(p,temp)!=HeatColor(p,_scale.temperature) ||
         (temp>50)!=(_scale.temperature>50) ||
         (temp>threshold+.25)!=(_scale.temperature>threshold+.25)));
    if (showScale && (paletteChanged || pointerChanged || threshold!=_scale.value ||
        custom!=_scale.active || _scale.enabled!=canEdit || _scale.hidden)) _scale.needsDisplay=YES;
    _scale.value=threshold;
    _scale.active=custom;
    _scale.temperature=temp;
    if (!_painted || _scale.enabled!=canEdit || _scale.hidden==showScale) {
        if (!showScale) {
            if (self.window.firstResponder==_scale) [self.window makeFirstResponder:self];
            _scale.keyboardFocus=NO;
            [_scale stopSnap];
        }
        _scale.hidden=!showScale;
        _scale.enabled=canEdit;
        [self.window invalidateCursorRectsForView:_scale];
    }
    if (!_painted || _automatic.enabled!=ready) {
        _automatic.enabled=ready;
        _cooling.enabled=ready;
        _custom.enabled=ready;
    }
    if (paletteChanged || _shownMode!=mode || (custom && _shownThreshold!=HalfDegree(threshold)))
        [self showCustomValue:threshold selected:custom];
    if (paletteChanged || _shownMode!=mode) {
        _autoLabel.hidden=mode!=FBAutomatic;
        if (paletteChanged) _autoLabel.textColor=RGB(p.secondary);
        [CATransaction begin]; [CATransaction setDisableActions:YES];
        if (paletteChanged) {
            self.layer.backgroundColor = RGB(p.surface).CGColor;
            self.layer.borderColor = RGB(p.edge).CGColor;
            _pill.backgroundColor = RGB(p.pill).CGColor;
            _pill.borderColor = RGB(p.edge).CGColor;
            _pill.shadowOpacity = _dark?.45:.12;
        }
        NSButton *selected = custom ? _custom : mode==FBCooling ? _cooling : mode==FBAutomatic ? _automatic : nil;
        BOOL slide = animated && motion && !_pill.hidden && selected && _shownMode!=mode;
        // Retarget both the position and width from the visible pill during rapid switches.
        CALayer *from = _pill.presentationLayer ?: _pill;
        CGPoint old = from.position;
        CGSize oldSize = from.bounds.size;
        [_pill removeAnimationForKey:@"select"];
        _pill.hidden = selected==nil;
        if (selected) _pill.frame = selected.frame;
        if (slide) {
            CABasicAnimation *move = [CABasicAnimation animationWithKeyPath:@"position"];
            move.fromValue = [NSValue valueWithPoint:old];
            move.toValue = [NSValue valueWithPoint:_pill.position];
            CABasicAnimation *resize = [CABasicAnimation animationWithKeyPath:@"bounds.size"];
            resize.fromValue = [NSValue valueWithSize:oldSize];
            resize.toValue = [NSValue valueWithSize:_pill.bounds.size];
            CAAnimationGroup *a = [CAAnimationGroup animation];
            a.animations = @[move,resize];
            a.preferredFrameRateRange = FBRefreshForView(self);
            move.preferredFrameRateRange = resize.preferredFrameRateRange = a.preferredFrameRateRange;
            move.duration = resize.duration = a.duration = .22;
            a.timingFunction = [CAMediaTimingFunction functionWithControlPoints:.2 :.8 :.2 :1];
            [_pill addAnimation:a forKey:@"select"];
        }
        [CATransaction commit];
        BOOL automatic = mode==FBAutomatic, cooling = mode==FBCooling;
        _automatic.attributedTitle = Label(Localized(@"自动",@"Auto"),PanelFont(13,automatic),automatic?p.ink:p.secondary);
        _automatic.accessibilityValue = @(automatic);
        NSMutableAttributedString *title = [Label(Localized(@"酷冷",@"Cool"),PanelFont(13,cooling),cooling?p.ink:p.secondary) mutableCopy];
        if (cooling) [title appendAttributedString:Label(@" 42°",Digits(13),p.ink)];
        _cooling.attributedTitle = title;
        _cooling.accessibilityLabel = cooling ? Localized(@"酷冷 42 摄氏度",@"Cool 42 degrees Celsius") : Localized(@"酷冷",@"Cool");
        _cooling.accessibilityValue = @(cooling);
        _shownMode=mode;
    }
    // Only the helper knows when the cooling preset is boosting. The saved
    // custom value can be higher than the actual exhaust temperature.
    BOOL boost = ready && mode==FBCooling && _reading.surge;
    BOOL followTarget = motion && _targetUntil > CACurrentMediaTime() &&
        _reading.targetRPM > 0 && isfinite(_reading.rpm) && _reading.rpm > 0;
    double airflow = followTarget ? _reading.targetRPM : _reading.rpm;
    BOOL confirmedBoost = _reading.availability==FBReady && _reading.mode==FBCooling && _reading.surge;
    [_stage updateTemperature:temp rpm:airflow surge:confirmedBoost dark:_dark animated:motion];
    NSString *tag = boost?Localized(@"快降",@"Boost"):nil;
    switch (_reading.availability) {
        case FBReconnecting: tag=Localized(@"重连中",@"Retrying"); break;
        case FBMonitor: tag=Localized(@"仅监控",@"Read only"); break;
        case FBUnavailable: tag=Localized(@"无读数",@"No data"); break;
        case FBFailed: tag=Localized(@"写入失败",@"Write failed"); break;
        case FBReady:
            if (!_pending && !_scale.tracking) {
                if (_reading.mode==FBSystem) tag=Localized(@"系统",@"System");
                if (_reading.mode==FBExternal) tag=Localized(@"已接管",@"External");
            }
            break;
    }
    // A new raw sample need not invalidate every view. Compare the exact
    // display values, including unrounded palette and wind thresholds.
    NSInteger rpm = isfinite(_reading.rpm) ? lround(Constrain(_reading.rpm,0,999999)) : -1;
    double degrees = isfinite(temp) ? round(temp) : -INFINITY;
    unsigned ink = temp>=47 ? HeatColor(p,temp) : p.ink;
    int wind = WindCount(_reading.rpm);
    BOOL degreeChanged = !_painted || degrees!=_shownDegrees ||
        (degrees==0 && signbit(degrees)!=signbit(_shownDegrees));
    BOOL speedChanged = !_painted || rpm!=_shownRPM;
    BOOL noteChanged = !_painted || !(_shownTag==tag || [_shownTag isEqualToString:tag]);
    // Keep only the currently visible strings. The status and RPM share
    // a right-aligned line, so an RPM width change moves both.
    if (paletteChanged || degreeChanged || ink!=_shownInk) {
        NSString *number=isfinite(temp)?[NSString stringWithFormat:@"%.0f°",degrees]:@"—";
        _temperatureLabel=Label(number,Digits(number.length>3?52:64),ink);
        [self setNeedsDisplayInRect:NSMakeRect(0,0,300,98)];
    }
    if (paletteChanged || speedChanged || noteChanged) {
        _speedLabel=Label(RPMText(_reading.rpm),Digits(13),boost?p.ink:p.secondary);
        [self setNeedsDisplayInRect:NSMakeRect(108,36,192,32)];
    }
    if (paletteChanged || noteChanged) {
        NSMutableAttributedString *note=tag?[Label(tag,PanelFont(12,YES),boost?p.cool:p.secondary) mutableCopy]:nil;
        if (boost) [note appendAttributedString:Label(@" ·",Digits(12),p.cool)];
        _statusLabel=note;
    }
    if (speedChanged || degreeChanged || noteChanged) {
        NSString *summary = [NSString stringWithFormat:Localized(@"屏下出风口 %@，风扇 %@",@"Exhaust %@, fan %@"),
                             _temperatureLabel.string,_speedLabel.string];
        self.accessibilityLabel = tag ? [summary stringByAppendingFormat:@" · %@",tag] : summary;
    }
    if (wind!=_shownWind) [self setNeedsDisplayInRect:NSMakeRect(210,68,72,14)];
    if (paletteChanged) self.needsDisplay=YES;
    _shownInk=ink;
    _shownTag=tag;
    _shownDegrees=degrees;
    _shownRPM=rpm;
    _shownWind=wind;
    _painted=YES;
}
- (void)drawRect:(NSRect)dirtyRect {
    Palette p = _dark ? Dark : Light;
    if ([self needsToDrawRect:NSMakeRect(15,16,_temperatureLabel.size.width+10,82)])
        DrawLabel(_temperatureLabel,20,62,0);
    if ([self needsToDrawRect:NSMakeRect(108,36,192,32)]) {
        DrawLabel(_speedLabel,280,55,1);
        if (_statusLabel) DrawLabel(_statusLabel,276-_speedLabel.size.width,55,1);
    }
    if ([self needsToDrawRect:NSMakeRect(210,68,72,14)]) {
        for (int i=0; i<5; i++)
            RoundRect(NSMakeRect(213+i*14,74-i,11,4+i),2,i<_shownWind?p.secondary:p.unlit,0);
    }
    if ([self needsToDrawRect:NSMakeRect(20,272,260,36)]) RoundRect(NSMakeRect(20,272,260,36),18,p.well,p.edge);
}
@end

// Static 16 pt monochrome template, including the 0.78 pt central axle.
static NSImage *FanImage(void) {
    NSImage *image = [NSImage imageWithSize:NSMakeSize(16,16) flipped:YES drawingHandler:^BOOL(NSRect dst) {
        (void)dst;
        CGContextRef ctx = NSGraphicsContext.currentContext.CGContext;
        CGContextSetFillColorWithColor(ctx, NSColor.blackColor.CGColor);
        for (int i=0;i<3;i++) {
            CGContextSaveGState(ctx);
            CGContextTranslateCTM(ctx,8,8);
            CGContextRotateCTM(ctx, i*2*M_PI/3);
            CGContextTranslateCTM(ctx,-8,-8);
            CGContextMoveToPoint(ctx,7.567,6.669);
            CGContextAddCurveToPoint(ctx,6.921,4.135,8.525,2.445,9.279,1.984);
            CGContextAddQuadCurveToPoint(ctx,11.252,2.587,12.711,4.047);
            CGContextAddCurveToPoint(ctx,11.037,3.896,9.261,4.848,8.479,6.684);
            CGContextAddQuadCurveToPoint(ctx,8.022,6.750,7.567,6.669);
            CGContextClosePath(ctx); CGContextFillPath(ctx);
            CGContextRestoreGState(ctx);
        }
        CGContextFillEllipseInRect(ctx,CGRectMake(7.22,7.22,1.56,1.56));
        return YES;
    }];
    image.template = YES;
    image.accessibilityDescription = @"fan";
    return image;
}

@interface FBPresenter : NSObject <NSPopoverDelegate, NSApplicationDelegate>
@property(nonatomic,strong) NSStatusBarButton *button;
@property(nonatomic,strong) NSMenu *menu;
@property(nonatomic,strong) NSPopover *popover;
@property(nonatomic,strong) FBPanel *panel;
@property(nonatomic) FBAction action;
@property(nonatomic) FBReading latest;
@property(nonatomic) BOOL hasReading;
@end

@implementation FBPresenter
- (void)click:(NSStatusBarButton *)sender {
    NSEvent *event = NSApp.currentEvent;
    if (event.type==NSEventTypeRightMouseUp || (event.modifierFlags & NSEventModifierFlagControl)) {
        [_popover close];
        [NSMenu popUpContextMenu:_menu withEvent:event forView:sender];
        return;
    }
    if (_popover.shown) { [_popover performClose:nil]; return; }
    [self showPanel];
}

// Opening fan again from Finder or Spotlight should still reveal its only
// view, including when macOS has hidden a crowded status item behind the notch.
- (BOOL)applicationShouldHandleReopen:(NSApplication *)app hasVisibleWindows:(BOOL)flag {
    if (!_popover.shown) [self showPanel];
    return NO;
}

- (void)showPanel {
    NSStatusBarButton *sender = _button;
    if (!_popover) {
        _panel = [[FBPanel alloc] initWithFrame:NSMakeRect(0,0,300,328)];
        _panel.action = _action;
        NSViewController *vc = [NSViewController new];
        vc.view = _panel;
        _popover = [NSPopover new];
        _popover.delegate = self;
        _panel.popover = _popover;
        _popover.contentViewController = vc;
        _popover.contentSize = NSMakeSize(300,328);
        _popover.behavior = NSPopoverBehaviorTransient;
        _popover.animates = Motion();
    }
    if (_hasReading) [_panel showReading:_latest reply:NO];
    _action(FBRefresh,0);
    [_panel setVisible:YES];
    [_popover showRelativeToRect:NSInsetRect(sender.bounds,0,-2) ofView:sender preferredEdge:NSRectEdgeMinY];
    [_panel.window makeKeyWindow];
    [_panel.window makeFirstResponder:_panel];
    [sender highlight:YES];
}
- (void)popoverDidShow:(NSNotification *)notification {
    // Keep keyboard focus off the live threshold until the user tabs to it.
    [_panel.window makeFirstResponder:_panel];
}
- (void)popoverWillClose:(NSNotification *)notification {
    [_panel setVisible:NO];
    [_button highlight:NO];
}
- (void)sleep:(NSNotification *)note { [_popover close]; }
- (void)wake:(NSNotification *)note { _action(FBRefresh,0); }
- (void)motionChanged:(NSNotification *)note {
    if (_popover.shown) {
        [_panel setVisible:NO];
        [_panel setVisible:YES];
    }
    _popover.animates = Motion();
}
@end

static FBPresenter *presenter;
void FBInstall(void *button, void *menu, FBAction action) {
    presenter = [FBPresenter new];
    presenter.button = (__bridge NSStatusBarButton *)button;
    presenter.menu = (__bridge NSMenu *)menu;
    presenter.action = action;
    NSApp.delegate = presenter;
    NSStatusBarButton *b = presenter.button;
    b.image = FanImage();
    b.imagePosition = NSImageOnly;
    b.accessibilityLabel = @"fan";
    b.target = presenter;
    b.action = @selector(click:);
    [b sendActionOn:NSEventMaskLeftMouseUp|NSEventMaskRightMouseUp];
    NSNotificationCenter *center = NSWorkspace.sharedWorkspace.notificationCenter;
    [center addObserver:presenter selector:@selector(sleep:) name:NSWorkspaceWillSleepNotification object:nil];
    [center addObserver:presenter selector:@selector(wake:) name:NSWorkspaceDidWakeNotification object:nil];
    [center addObserver:presenter selector:@selector(motionChanged:) name:NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification object:nil];
}

void FBDisplay(double temperature,double rpm,double threshold,int32_t mode,
               int32_t availability,bool surge,bool reply,double targetRPM) {
    FBReading data = {temperature,rpm,threshold,mode,availability,surge,targetRPM};
    presenter.latest = data;
    presenter.hasReading = YES;
    [presenter.panel showReading:data reply:reply];
}
