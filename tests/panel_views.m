#import "FBPanel.h"
#import "FBStage.h"
#import "FBRefresh.h"
#import <QuartzCore/QuartzCore.h>
#import <assert.h>

static bool chinese;

static int lastAction;
static double lastThreshold;
static int actions;
static void Record(int32_t action, double threshold) {
    actions++;
    lastAction=action;
    lastThreshold=threshold;
}

static void CheckSelection(FBPanel *panel, NSButton *selected, double value) {
    CALayer *pill=[panel valueForKey:@"pill"];
    NSView *scale=[panel valueForKey:@"scale"];
    NSTextField *label=[panel valueForKey:@"autoLabel"];
    NSButton *automatic=[panel valueForKey:@"automatic"];
    NSButton *cool=[panel valueForKey:@"cooling"];
    NSButton *custom=[panel valueForKey:@"custom"];
    NSAttributedString *temperature=[panel valueForKey:@"temperatureLabel"];
    NSAttributedString *rpm=[panel valueForKey:@"speedLabel"];
    NSAttributedString *status=[panel valueForKey:@"statusLabel"];
    if (status) assert(20+temperature.size.width+6 < 276-rpm.size.width-status.size.width);
    assert(pill.hidden==(selected==nil));
    if (selected) assert(CGRectEqualToRect(pill.frame,selected.frame));
    for (NSButton *button in @[automatic,cool,custom]) {
        assert([button.accessibilityValue boolValue]==(button==selected));
        assert(button.attributedTitle.size.width<button.frame.size.width-8);
    }
    assert(label && label.hidden==(selected!=automatic));
    if (selected==automatic) {
        assert([label.stringValue isEqualToString:chinese ? @"fan 自动温控" : @"Automatic fan control"]);
        assert(label.intrinsicContentSize.width < label.frame.size.width);
    }
    assert(scale.hidden==(selected!=cool && selected!=custom));
    if (scale.hidden) assert(!scale.isAccessibilityEnabled && !scale.acceptsFirstResponder);
    if (selected==cool) assert([scale.accessibilityValue doubleValue]==42);
    assert([[panel valueForKeyPath:@"scale.active"] boolValue]==(selected==custom));
    if (selected==custom) {
        assert(round([scale.accessibilityValue doubleValue]*2)/2==value);
        assert(([custom.accessibilityLabel containsString:[NSString stringWithFormat:@"%g",value]]));
    }
    NSString *customName=chinese?@"自定":@"Custom";
    NSString *title=selected==custom?[NSString stringWithFormat:@"%@ %g°",customName,value]:customName;
    assert([custom.attributedTitle.string isEqualToString:title]);
    NSString *coolTitle=selected==cool?(chinese?@"酷冷 42°":@"Cool 42°"):(chinese?@"酷冷":@"Cool");
    assert([cool.attributedTitle.string isEqualToString:coolTitle]);
    assert([automatic.attributedTitle.string isEqualToString:chinese?@"自动":@"Auto"]);
}

static NSEvent *Pointer(NSView *scale, NSEventType type, CGFloat x) {
    NSPoint point=[scale convertPoint:NSMakePoint(x,18) toView:nil];
    return [NSEvent mouseEventWithType:type location:point modifierFlags:0 timestamp:0
        windowNumber:scale.window.windowNumber context:nil eventNumber:1 clickCount:1 pressure:1];
}

static int Animations(CALayer *layer) {
    int n = (int)layer.animationKeys.count;
    if (layer.mask) n+=Animations(layer.mask);
    for (CALayer *child in layer.sublayers) n+=Animations(child);
    return n;
}

// The only visible shapes behind the chassis should be filled specks.
// Inspect masks as well so a dashed gradient cannot reintroduce the rays.
static void CheckNoStrokes(CALayer *layer, CALayer *chassis) {
    if (layer==chassis) return;
    if ([layer isKindOfClass:CAShapeLayer.class]) assert(!((CAShapeLayer *)layer).strokeColor);
    if (layer.mask) CheckNoStrokes(layer.mask,chassis);
    for (CALayer *child in layer.sublayers) CheckNoStrokes(child,chassis);
}

static CGFloat FlightBend(CGPathRef path) {
    // Measure the departure of the join from the straight vent-to-tip line.
    // Two cubic segments with collinear controls would still look like rays.
    assert(path);
    __block CGPoint start,join,end;
    __block int count=0;
    CGPathApplyWithBlock(path, ^(const CGPathElement *element) {
        if (!count) {
            assert(element->type==kCGPathElementMoveToPoint);
            start=element->points[0];
        } else {
            assert(element->type==kCGPathElementAddCurveToPoint);
            if (count==1) join=element->points[2];
            else end=element->points[2];
        }
        count++;
    });
    assert(count==3 && fabs(start.x-125.4)<6 && fabs(start.y-81.7)<6);
    assert(start.x>join.x && join.x>end.x);
    assert(CGRectContainsRect(CGRectMake(0,0,128,96),CGPathGetPathBoundingBox(path)));
    CGFloat dx=end.x-start.x,dy=end.y-start.y;
    return fabs(dx*(join.y-start.y)-dy*(join.x-start.x))/hypot(dx,dy);
}

static void CheckFlights(FBStage *stage, NSUInteger count, CAFrameRateRange expected) {
    CALayer *motes=[stage valueForKey:@"motesLayer"];
    assert(motes.sublayers.count==count);
    CheckNoStrokes(stage.layer,[stage valueForKey:@"chassisLayer"]);
    CGFloat smallest=CGFLOAT_MAX,largest=0;
    NSUInteger curved=0;
    // Uneven independent periods can accidentally synchronize the entire
    // plume. Verify the outlet stays populated beyond the first cycle.
    NSUInteger nearVent[600]={0};
    double settled = [motes.sublayers.firstObject animationForKey:@"fanbar.airflow.mote"].beginTime + 4;
    for (CAShapeLayer *mote in motes.sublayers) {
        CGRect dot=CGPathGetPathBoundingBox(mote.path);
        CGFloat size=CGRectGetWidth(dot);
        assert(size>0 && fabs(size-CGRectGetHeight(dot))<.01);
        smallest=MIN(smallest,size);
        largest=MAX(largest,size);
        CAAnimationGroup *group=(id)[mote animationForKey:@"fanbar.airflow.mote"];
        assert(group && group.animations.count==2 && group.duration>0);
        for (int tick=0; tick<600; tick++) {
            double phase=fmod((settled-group.beginTime+group.timeOffset+tick*.05)/group.duration,1);
            if (phase>.035 && phase<.35) nearVent[tick]++;
        }
        assert(CAFrameRateRangeIsEqualToRange(group.preferredFrameRateRange,expected));
        CAKeyframeAnimation *position=nil,*fade=nil;
        for (CAKeyframeAnimation *a in group.animations) {
            assert(CAFrameRateRangeIsEqualToRange(a.preferredFrameRateRange,expected));
            if ([a.keyPath isEqualToString:@"position"]) position=a;
            if ([a.keyPath isEqualToString:@"opacity"]) fade=a;
        }
        if (FlightBend(position.path)>.75) curved++;
        assert(fade.values.count>=3 && [fade.values.lastObject doubleValue]==0);
        assert([[fade.values valueForKeyPath:@"@max.self"] doubleValue]>.1);
    }
    assert(largest-smallest>.25 && curved>=count/2);
    for (int tick=0; tick<600; tick++)
        assert(nearVent[tick]>0 && nearVent[tick]<count);
}

static void CheckFrameRanges(FBStage *stage) {
    CAFrameRateRange vrr = FBRefreshRange(120, 1.0 / 24);
    assert(vrr.minimum == 24 && vrr.preferred == 120 && vrr.maximum == 120);
    assert(CAFrameRateRangeIsEqualToRange(FBRefreshRange(60, 1.0 / 60), CAFrameRateRangeDefault));
    assert(CAFrameRateRangeIsEqualToRange(FBRefreshRange(120, 0), CAFrameRateRangeDefault));
    assert(CAFrameRateRangeIsEqualToRange(FBRefreshRange(0, NAN), CAFrameRateRangeDefault));
    CAFrameRateRange expected = FBRefreshForView(stage);
    CALayer *motes = [stage valueForKey:@"motesLayer"];
    for (int pass = 0; pass < 2; pass++) {
        [stage updateTemperature:44 rpm:2000 surge:NO dark:NO animated:YES];
        CheckFlights(stage,20,expected);
        [stage updateTemperature:48 rpm:2100 surge:NO dark:NO animated:YES];
        CheckFlights(stage,24,expected);
        [stage updateTemperature:48 rpm:4750 surge:YES dark:NO animated:YES];
        CheckFlights(stage,48,expected);
        assert(![motes animationForKey:@"fanbar.airflow.reach"]);
        assert(CATransform3DIsIdentity(motes.transform));
        CAAnimationGroup *reach = nil;
        for (CALayer *mote in motes.sublayers) {
            assert(mote.opacity==0);
            reach = (id)[mote animationForKey:@"fanbar.airflow.spin"];
            if (reach) break;
        }
        assert(reach && reach.timingFunction && reach.duration>.6 && reach.duration<1.5);
        assert(reach.animations.firstObject.speed>0 && reach.animations.firstObject.speed<1);
        CALayer *sheen = [stage valueForKey:@"thermalSheen"];
        CABasicAnimation *diffuse = (id)[sheen.mask animationForKey:@"fanbar.airflow.reach"];
        assert([diffuse.keyPath isEqualToString:@"contents"] && diffuse.duration==reach.duration);
        assert(diffuse.fromValue!=diffuse.toValue && diffuse.toValue==sheen.mask.contents);
        assert(CAFrameRateRangeIsEqualToRange(reach.preferredFrameRateRange, expected));
        [stage updateTemperature:35 rpm:3353 surge:NO dark:NO animated:NO];
        assert(!Animations(stage.layer) && motes.sublayers.count==48);
        NSUInteger visible=0;
        for (CAShapeLayer *dot in motes.sublayers)
            if (dot.opacity>.1 && dot.position.x<126 && dot.position.x>0) visible++;
        assert(visible>=motes.sublayers.count/2);
        [stage stopAnimations];
        assert(!Animations(stage.layer));
    }
}

// Measure the actual animation paths independently of the mask generator.
static CGFloat MeanFlightY(CALayer *motes, CGFloat x) {
    CGFloat sum=0;
    assert(motes.sublayers.count);
    for (CALayer *mote in motes.sublayers) {
        CAAnimationGroup *flight=(id)[mote animationForKey:@"fanbar.airflow.mote"];
        CAKeyframeAnimation *position=(id)flight.animations.firstObject;
        assert([position.keyPath isEqualToString:@"position"] && position.path);
        CGPathRef path=CGPathCreateCopyByFlattening(position.path,.02);
        assert(path);
        __block CGFloat y=NAN;
        __block CGPoint prev=CGPointZero;
        CGPathApplyWithBlock(path, ^(const CGPathElement *segment) {
            CGPoint p=segment->points[0];
            if (segment->type==kCGPathElementAddLineToPoint && prev.x>=x && p.x<x)
                y=prev.y+(p.y-prev.y)*(x-prev.x)/(p.x-prev.x);
            prev=p;
        });
        CGPathRelease(path);
        assert(isfinite(y));
        sum+=y;
    }
    return sum/motes.sublayers.count;
}

static void CheckSheenShape(FBStage *stage, double c, double rpm, BOOL dark) {
    [stage updateTemperature:c rpm:rpm surge:NO dark:dark animated:YES];
    CALayer *sheen=[stage valueForKey:@"thermalSheen"];
    CALayer *motes=[stage valueForKey:@"motesLayer"];
    assert(sheen.mask && !sheen.hidden);
    // Render the isolated glow over transparency. The base and moving dust
    // must not contribute to the measured profile. Coordinates are in stage pt.
    enum { left=96, top=56, scale=4, width=56*scale, height=40*scale };
    uint8_t pixels[height][width][4]={0};
    CGColorSpaceRef rgb=CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx=CGBitmapContextCreate(pixels,width,height,8,sizeof pixels[0],rgb,
        kCGImageAlphaPremultipliedLast|kCGBitmapByteOrder32Big);
    CGColorSpaceRelease(rgb);
    assert(ctx);
    CGContextTranslateCTM(ctx,0,height);
    CGContextScaleCTM(ctx,scale,-scale);
    CGContextTranslateCTM(ctx,CGRectGetMinX(sheen.frame)-left,CGRectGetMinY(sheen.frame)-top);
    [sheen renderInContext:ctx];
    CGContextRelease(ctx);

    const int samples[]={110,116,121};
    int lastPeak=0;
    for (int i=0;i<3;i++) {
        int x=(samples[i]-left)*scale,peak=0;
        double mass=0,moment=0;
        for (int y=0;y<height;y++) {
            int alpha=pixels[y][x][3];
            if (alpha>pixels[peak][x][3]) peak=y;
            mass+=alpha;
            moment+=alpha*(top+(y+.5)/scale);
        }
        assert(mass>0);
        CGFloat center=MeanFlightY(motes,left+(x+.5)/scale);
        assert(fabs(moment/mass-center)<1.1);
        // Both flanks must fade through intermediate values. A clipped
        // strip would have a single antialiased boundary at each edge.
        int above=0,below=0;
        int maximum=pixels[peak][x][3];
        assert(maximum>=lastPeak && maximum<=42);
        lastPeak=maximum;
        for (int y=0;y<height;y++) {
            int a=pixels[y][x][3];
            if (a>.1*maximum && a<.9*maximum) {
                if (y<peak) above++;
                if (y>peak) below++;
            }
        }
        assert(above>=2*scale && below>=2*scale);
    }
    assert(lastPeak>=12);
    // The plume must stay behind the display, with no bright band under the base.
    for (int y=0;y<height;y++)
        for (int x=(133-left)*scale;x<width;x++)
            assert(pixels[y][x][3] <= (y<(82-top)*scale ? 1 : 6));
}

static unsigned CheckParticles(FBStage *stage, double c, double rpm, BOOL surge, BOOL dark, BOOL animated) {
    [stage updateTemperature:c rpm:rpm surge:surge dark:dark animated:animated];
    CALayer *motes=[stage valueForKey:@"motesLayer"];
    if (!isfinite(c) || !isfinite(rpm) || rpm<=0) {
        assert(!motes.sublayers.count);
        assert(!Animations(stage.layer));
        return 0;
    }
    assert(motes.sublayers.count);
    CAShapeLayer *first=(CAShapeLayer *)motes.sublayers.firstObject;
    assert(first.fillColor && CGColorGetNumberOfComponents(first.fillColor)==4);
    CALayer *sheen=[stage valueForKey:@"thermalSheen"];
    assert(CGColorEqualToColor(sheen.backgroundColor,first.fillColor));
    const CGFloat *rgba=CGColorGetComponents(first.fillColor);
    for (CAShapeLayer *mote in motes.sublayers) {
        assert(CGColorEqualToColor(mote.fillColor,first.fillColor));
        assert(([mote animationForKey:@"fanbar.airflow.mote"]!=nil)==animated);
    }
    if (c>=47) assert(rgba[0]>rgba[1] && rgba[1]>rgba[2]);
    if (c<=28) assert(rgba[0]<rgba[1] && rgba[1]<rgba[2]);
    return (lround(rgba[0]*255)<<16) | (lround(rgba[1]*255)<<8) | lround(rgba[2]*255);
}

static void CheckTintAnimation(CALayer *layer, NSString *path, BOOL animated) {
    CABasicAnimation *tint=(id)[layer animationForKey:@"fanbar.airflow.tint"];
    if (!animated) {
        assert(!tint);
        return;
    }
    assert([tint isKindOfClass:CABasicAnimation.class] && [tint.keyPath isEqualToString:path]);
    assert(tint.duration>0 && tint.duration<2);
}

static void CheckAirTemperature(FBStage *stage, BOOL dark, BOOL animated) {
    CALayer *motes=[stage valueForKey:@"motesLayer"];
    CALayer *sheen=[stage valueForKey:@"thermalSheen"];
    unsigned cool=CheckParticles(stage,28,3430,NO,dark,animated);
    assert(cool==(dark?0xA9BCC9:0x4A5D6B));
    assert(sheen.opacity>=.035 && sheen.opacity<=.07);
    id mask=sheen.mask.contents;
    float priorOpacity=sheen.opacity;
    // Compare unrounded channels at every tenth, including 35.1/35.2 and
    // 45.1/45.2. Adjacent samples may share the same 8-bit display color.
    CGFloat ramp[151][3];
    for (int i=0;i<=150;i++) {
        CheckParticles(stage,35+i/10.,3430,NO,dark,animated);
        assert(mask && sheen.mask.contents==mask);
        assert(sheen.opacity>=priorOpacity && sheen.opacity-priorOpacity<.005);
        priorOpacity=sheen.opacity;
        const CGFloat *rgb=CGColorGetComponents(((CAShapeLayer *)motes.sublayers.firstObject).fillColor);
        for (int j=0;j<3;j++) ramp[i][j]=rgb[j];
        if (i==0 || i==150) {
            unsigned expected=i==0 ? cool : (dark?0xEE7A5C:0x8C3A24);
            for (int j=0;j<3;j++)
                assert(fabs(rgb[j]-((expected>>(16-8*j))&255)/255.)<1e-6);
        }
        if (i>0) {
            CGFloat delta=(rgb[0]-rgb[1])-(ramp[i-1][0]-ramp[i-1][1]);
            assert(delta>0 && delta<.02);
        }
    }
    assert(sheen.opacity>=.095 && sheen.opacity<=.165);
    assert(CheckParticles(stage,60,3430,NO,dark,animated)==(dark?0xEE7A5C:0x8C3A24));
    for (int i=150;i>=0;i--) {
        CheckParticles(stage,35+i/10.,3430,NO,dark,animated);
        const CGFloat *rgb=CGColorGetComponents(((CAShapeLayer *)motes.sublayers.firstObject).fillColor);
        for (int j=0;j<3;j++) assert(fabs(rgb[j]-ramp[i][j])<1e-6);
    }
    unsigned warm=CheckParticles(stage,48,3430,NO,dark,animated);
    assert(CheckParticles(stage,28,3430,NO,dark,animated)==cool);
    assert(CheckParticles(stage,48,2100,NO,dark,animated)==warm);
    assert(CheckParticles(stage,48,2100,YES,dark,animated)==warm);
    assert(CheckParticles(stage,48,4750,YES,dark,animated)==warm);

    // Color changes must not restart flights in the same airflow pattern.
    unsigned copper=CheckParticles(stage,47,3430,NO,dark,animated);
    CALayer *first=motes.sublayers.firstObject;
    CFTimeInterval start=[first animationForKey:@"fanbar.airflow.mote"].beginTime;
    assert(CheckParticles(stage,52,3430,NO,dark,animated)!=copper);
    assert(first==motes.sublayers.firstObject);
    CheckTintAnimation(sheen,@"backgroundColor",animated);
    for (CALayer *particle in motes.sublayers) CheckTintAnimation(particle,@"fillColor",animated);
    if (!animated) assert(!Animations(stage.layer));
    if (animated) assert(start==[first animationForKey:@"fanbar.airflow.mote"].beginTime);

    float activeOpacity=sheen.opacity;
    CheckParticles(stage,52,0,NO,dark,animated);
    assert(sheen.opacity>0 && sheen.opacity<activeOpacity);
    CheckParticles(stage,52,3430,NO,dark,animated);
    CheckParticles(stage,NAN,3430,YES,dark,animated);
    assert(sheen.opacity==0 || sheen.hidden);
    CheckParticles(stage,28,3430,NO,dark,animated);
    CheckParticles(stage,28,NAN,YES,dark,animated);
}

static void CheckCoolingTransition(FBPanel *panel, FBStage *stage) {
    FBReading base={39,2800,50,FBAutomatic,FBReady,false,0};
    FBReading cooling={39,2800,50,FBCooling,FBReady,false,3780};
    CALayer *motes=[stage valueForKey:@"motesLayer"];
    CALayer *outgoing=[stage valueForKey:@"outgoing"];
    NSButton *cool=[panel valueForKey:@"cooling"];
    [panel showReading:base reply:YES];
    [panel setVisible:YES];
    [cool performClick:nil];
    assert(motes.sublayers.count==20 && !outgoing.sublayers.count);
    FBReading rejected=base;
    rejected.targetRPM=3780;
    rejected.availability=FBFailed;
    [panel showReading:rejected reply:YES];
    assert(motes.sublayers.count==20 && !outgoing.sublayers.count);
    [panel showReading:base reply:NO];
    [cool performClick:nil];
    [panel showReading:cooling reply:YES];
    assert([[panel valueForKey:@"shownRPM"] integerValue]==2800 && ![panel valueForKey:@"shownTag"]);
    if (!NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
        assert(motes.sublayers.count==48 && outgoing.sublayers.count==20);
        for (CALayer *tail in outgoing.sublayers) {
            CAAnimation *last=[tail animationForKey:@"fanbar.airflow.last"];
            assert(last && !last.repeatCount && last.duration>0);
        }
        // Confirmed demand can lead the tachometer. Its readback must not
        // restart the ramp, even with a few RPM of noise around 3200.
        CALayer *first=motes.sublayers.firstObject;
        double start=[first animationForKey:@"fanbar.airflow.mote"].beginTime;
        cooling.targetRPM=0;
        cooling.rpm=3220;
        [panel showReading:cooling reply:NO];
        cooling.rpm=3195;
        [panel showReading:cooling reply:NO];
        assert(motes.sublayers.firstObject==first && [first animationForKey:@"fanbar.airflow.mote"].beginTime==start);
        cooling.rpm=3080;
        [panel showReading:cooling reply:NO];
        assert(motes.sublayers.count==20);
    }
    cooling.rpm=0;
    [panel showReading:cooling reply:NO];
    assert(!outgoing.sublayers.count && !motes.sublayers.count && !Animations(stage.layer));
    [panel setVisible:NO];
    assert(!Animations(panel.layer));
}

static void Render(FBPanel *panel,NSString *dir,NSString *name) {
    [panel layoutSubtreeIfNeeded];
    [panel displayIfNeeded];
    [CATransaction flush];
    NSBitmapImageRep *image = [[NSBitmapImageRep alloc] initWithBitmapDataPlanes:nil
        pixelsWide:600 pixelsHigh:656 bitsPerSample:8 samplesPerPixel:4 hasAlpha:YES
        isPlanar:NO colorSpaceName:NSCalibratedRGBColorSpace bytesPerRow:0 bitsPerPixel:0];
    image = [image bitmapImageRepByRetaggingWithColorSpace:NSColorSpace.sRGBColorSpace];
    NSGraphicsContext *g = [NSGraphicsContext graphicsContextWithBitmapImageRep:image];
    CGContextTranslateCTM(g.CGContext,0,656);
    CGContextScaleCTM(g.CGContext,2,-2);
    [panel.layer renderInContext:g.CGContext];
    NSData *bytes=[image representationUsingType:NSBitmapImageFileTypePNG properties:@{}];
    assert([bytes writeToFile:[dir stringByAppendingPathComponent:name] atomically:YES]);
}

int main(int argc, const char **argv) {
    @autoreleasepool {
        assert(argc==2);
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        chinese=FBPrefersChinese();
        const char *requested=getenv("FAN_LANGUAGE");
        if (requested) assert(!strcmp(requested,chinese?"zh":"en"));
        NSString *out = @(argv[1]);
        const NSRect rect = NSMakeRect(0,0,300,328);
        NSWindow *w = [[NSWindow alloc] initWithContentRect:rect styleMask:NSWindowStyleMaskBorderless
            backing:NSBackingStoreBuffered defer:NO];
        FBPanel *panel=[[FBPanel alloc] initWithFrame:rect];
        panel.action=Record;
        [w.contentView addSubview:panel];
        FBReading states[]={
            {52,2100,46,FBAutomatic,FBReady,false,0},
            {48,4750,50,FBCooling,FBReady,true,0},
            {44,2300,46,FBCooling,FBReady,false,0},
            {52,2100,46,FBAutomatic,FBReady,false,0},
            {48,1650,50,FBAutomatic,FBReady,false,0},
            {44,2300,42.5,FBCustom,FBReady,false,0},
            {44,2900,42,FBCustom,FBReady,false,0},
            {44,2300,44,FBCustom,FBReady,false,0},
            {NAN,NAN,46,FBUnknown,FBReconnecting,false,0},
            {36,0,46,FBExternal,FBReady,false,0},
            {48,2300,50,FBCustom,FBReady,false,0},
            {48,2300,50,FBSystem,FBReady,false,0},
            {48,2100,42.5,FBCooling,FBReady,false,0},
            {48,2100,42.5,FBCustom,FBReady,false,0},
            {36,3430,50,FBCooling,FBReady,false,0},
            {42,3430,50,FBCooling,FBReady,false,0},
            {48,3430,50,FBCooling,FBReady,false,0},
            {44,3430,50,FBCooling,FBReady,false,0},
            {47,3430,50,FBCooling,FBReady,false,0},
            {50,3430,50,FBCooling,FBReady,false,0},
            {35,3430,50,FBCooling,FBReady,false,0},
            {38,3430,50,FBCooling,FBReady,false,0},
            {40,3430,50,FBCooling,FBReady,false,0},
            {45,3430,50,FBCooling,FBReady,false,0},
            {34,2193,50,FBAutomatic,FBReady,false,0},
            {34,2193,50,FBCooling,FBReady,false,0},
            {34,2193,50,FBCustom,FBReady,false,0},
            {35,3353,50,FBCooling,FBReady,false,0},
            {48,4750,50,FBCooling,FBReady,true,0},
        };
        for (size_t i=0; i<sizeof(states)/sizeof(*states); i++) {
            panel.appearance=[NSAppearance appearanceNamed:((i>=3&&i<=5)||i==28)?NSAppearanceNameDarkAqua:NSAppearanceNameAqua];
            [panel showReading:states[i] reply:YES];
            [panel setVisible:YES];
            [panel setVisible:NO];
            assert(Animations(panel.layer)==0);
            Render(panel,out,[NSString stringWithFormat:@"panel-%02zu.png",i+1]);
        }
        FBStage *stage=[panel valueForKey:@"stage"];
        CheckFrameRanges(stage);
        for (int dark=0;dark<=1;dark++) {
            CheckSheenShape(stage,44,2300,dark);
            CheckSheenShape(stage,48,2100,dark);
            CheckSheenShape(stage,48,4750,dark);
            for (int animated=0;animated<=1;animated++)
                CheckAirTemperature(stage,dark,animated);
        }
        [stage updateTemperature:48 rpm:4750 surge:YES dark:NO animated:YES];
        assert(Animations(stage.layer)>0);
        [stage stopAnimations];
        assert(!Animations(stage.layer));
        [stage updateTemperature:48 rpm:4750 surge:YES dark:NO animated:YES];
        assert(Animations(stage.layer)>0);
        [stage updateTemperature:48 rpm:4750 surge:YES dark:NO animated:NO];
        assert(!Animations(stage.layer));
        [panel showReading:states[0] reply:YES];
        [panel setVisible:YES];
        NSView *scale=[panel valueForKey:@"scale"];
        NSButton *cool=[panel valueForKey:@"cooling"];
        NSButton *automatic=[panel valueForKey:@"automatic"];
        NSButton *custom=[panel valueForKey:@"custom"];
        assert(scale && cool && automatic && custom && !actions);
        assert(FBUnknown==0 && FBAutomatic==1 && FBCooling==2 && FBExternal==3 && FBSystem==4 && FBCustom==5);
        CheckSelection(panel,automatic,46);
        [scale setAccessibilityValue:@48];
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,130)];
        assert(![scale accessibilityPerformIncrement] && !actions);
        CheckSelection(panel,automatic,46);
        assert(scale.focusRingType==NSFocusRingTypeNone);
        assert([w makeFirstResponder:panel]);
        NSEvent *tab=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
            modifierFlags:0 timestamp:0 windowNumber:w.windowNumber context:nil
            characters:@"\t" charactersIgnoringModifiers:@"\t" isARepeat:NO keyCode:48];
        [panel keyDown:tab];
        assert(w.firstResponder!=scale);
        FBReading initialCustom=states[0];
        initialCustom.mode=FBCustom;
        [panel showReading:initialCustom reply:YES];
        CheckSelection(panel,custom,46);
        assert([scale.accessibilityLabel containsString:chinese?@"自定":@"Custom"]);
        assert([scale.accessibilityRole isEqualToString:NSAccessibilitySliderRole]);
        assert([scale.toolTip containsString:chinese?@"保存":@"save"]);
        assert([panel.accessibilityLabel containsString:chinese?@"屏下出风口":@"Exhaust"]);
        assert([w makeFirstResponder:panel]);
        [panel keyDown:tab];
        assert(w.firstResponder==scale && [[scale valueForKey:@"keyboardFocus"] boolValue]);
        Render(panel,out,@"focus-keyboard.png");
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        [scale mouseDragged:Pointer(scale,NSEventTypeLeftMouseDragged,221)];
        assert(![[scale valueForKey:@"keyboardFocus"] boolValue] && !actions);
        CheckSelection(panel,custom,49);
        assert([panel.accessibilityLabel containsString:@"52°"]);
        assert(![scale accessibilityPerformIncrement]);
        Render(panel,out,@"focus-pointer.png");
        [scale cancelOperation:nil];
        assert(!actions && [scale.accessibilityValue doubleValue]==46);
        CheckSelection(panel,custom,46);
        assert([w makeFirstResponder:panel]);
        [panel keyDown:tab];
        [panel setVisible:NO];
        assert(![[scale valueForKey:@"keyboardFocus"] boolValue]);
        [panel setVisible:YES];
        [scale setAccessibilityValue:@(NAN)];
        assert(!actions);
        assert([scale accessibilityPerformIncrement]);
        assert(actions==1 && lastAction==4 && lastThreshold==46.5);
        CheckSelection(panel,custom,46.5);
        assert(![scale accessibilityPerformIncrement]);
        [panel showReading:states[0] reply:NO];
        assert(!cool.enabled && !automatic.enabled && !custom.enabled && !scale.isAccessibilityEnabled);
        CheckSelection(panel,custom,46.5);
        [panel showReading:states[12] reply:YES];
        CheckSelection(panel,cool,42.5);
        assert([scale accessibilityPerformIncrement]);
        assert(actions==2 && lastAction==4 && lastThreshold==42.5); // same saved value, different mode
        [panel showReading:states[6] reply:YES];
        assert([scale accessibilityPerformDecrement]);
        assert(actions==2 && [scale.accessibilityValue doubleValue]==42); // already at the lower bound
        [panel showReading:states[8] reply:YES];
        assert(![scale accessibilityPerformIncrement] && !cool.enabled && !custom.enabled);
        CheckSelection(panel,nil,46);
        for (FBAvailability state=FBMonitor; state<=FBUnavailable; state++) {
            FBReading unavailable=states[1];
            unavailable.temperature=100;
            unavailable.rpm=9999;
            unavailable.availability=state;
            [panel showReading:unavailable reply:YES];
            CheckSelection(panel,nil,50);
            NSString *tag=state==FBMonitor?(chinese?@"仅监控":@"Read only"):(chinese?@"无读数":@"No data");
            assert([[panel valueForKey:@"shownTag"] isEqualToString:tag]);
            assert([panel.accessibilityLabel containsString:tag]);
            assert(!cool.enabled && !custom.enabled && !automatic.enabled);
        }
        [panel showReading:states[9] reply:YES];
        CheckSelection(panel,nil,46);
        assert(cool.enabled && custom.enabled && automatic.enabled);
        [panel showReading:states[11] reply:YES];
        CheckSelection(panel,nil,50);
        assert(cool.enabled && custom.enabled && automatic.enabled);

        // A preset switch preserves the custom value. Until its reply, block
        // a second request and keep the requested selection across stale polls.
        [panel showReading:states[10] reply:YES];
        assert(cool.enabled && custom.enabled && automatic.enabled);
        CheckSelection(panel,custom,50);
        [custom performClick:nil];
        assert(actions==2);
        [cool performClick:nil];
        assert(actions==3 && lastAction==2 && lastThreshold==50);
        [automatic performClick:nil];
        [panel showReading:states[10] reply:NO];
        assert(actions==3 && !automatic.enabled);
        CheckSelection(panel,cool,50);
        [panel showReading:states[1] reply:YES];
        CheckSelection(panel,cool,50);
        assert([[panel valueForKey:@"shownTag"] isEqualToString:chinese?@"快降":@"Boost"]); // exhaust 48, saved 50
        assert(scale.isAccessibilityEnabled);
        // Touching the preset or returning to it must not replace the saved 50°.
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,8)];
        CheckSelection(panel,cool,50);
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,8)];
        CheckSelection(panel,cool,50);
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,8)];
        [scale mouseDragged:Pointer(scale,NSEventTypeLeftMouseDragged,130)];
        CheckSelection(panel,custom,46);
        [scale mouseDragged:Pointer(scale,NSEventTypeLeftMouseDragged,8)];
        CheckSelection(panel,cool,50);
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,8)];
        CheckSelection(panel,cool,50);
        [scale setAccessibilityValue:@42];
        assert(actions==3 && [[panel valueForKey:@"shownTag"] isEqualToString:chinese?@"快降":@"Boost"]);
        CheckSelection(panel,cool,50);
        [automatic performClick:nil];
        assert(actions==4 && lastAction==1 && lastThreshold==50);
        assert(![panel valueForKey:@"shownTag"]);
        CheckSelection(panel,automatic,50);
        [panel showReading:states[1] reply:NO];
        CheckSelection(panel,automatic,50);
        assert(!automatic.enabled && !cool.enabled && !custom.enabled);
        [panel showReading:states[4] reply:YES];
        CheckSelection(panel,automatic,50);
        [custom performClick:nil];
        assert(actions==5 && lastAction==3 && lastThreshold==50);
        CheckSelection(panel,custom,50);
        CALayer *pill=[panel valueForKey:@"pill"];
        if (!NSWorkspace.sharedWorkspace.accessibilityDisplayShouldReduceMotion) {
            CAAnimationGroup *slide=(id)[pill animationForKey:@"select"];
            assert(slide.animations.count==2);
            assert(CAFrameRateRangeIsEqualToRange(slide.preferredFrameRateRange,FBRefreshForView(panel)));
        }
        [panel showReading:states[10] reply:YES];
        CheckSelection(panel,custom,50);

        // Keyboard, accessibility, and drag all edit the same custom value.
        [panel showReading:states[1] reply:YES];
        NSEvent *left=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
            modifierFlags:0 timestamp:0 windowNumber:w.windowNumber context:nil
            characters:@"\uf702" charactersIgnoringModifiers:@"\uf702" isARepeat:NO keyCode:123];
        [scale keyDown:left];
        assert(actions==5);
        CheckSelection(panel,cool,50);
        NSEvent *right=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
            modifierFlags:0 timestamp:0 windowNumber:w.windowNumber context:nil
            characters:@"\uf703" charactersIgnoringModifiers:@"\uf703" isARepeat:NO keyCode:124];
        [scale keyDown:right];
        assert(actions==6 && lastAction==4 && lastThreshold==42.5);
        CheckSelection(panel,custom,42.5);
        assert(![panel valueForKey:@"shownTag"]);
        [panel showReading:states[1] reply:YES];
        [scale setAccessibilityValue:@42.33];
        assert(actions==7 && lastAction==4 && lastThreshold==42.5);
        FBReading manual=states[13];
        manual.surge=true;
        [panel showReading:manual reply:YES];
        assert(![panel valueForKey:@"shownTag"]);
        CheckSelection(panel,custom,42.5);
        [panel showReading:states[12] reply:YES];
        CheckSelection(panel,cool,42.5);
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,23.25)];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,23.25)];
        assert(actions==8 && lastAction==4 && lastThreshold==42.5);
        [panel showReading:states[13] reply:YES];
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,23.25)];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,23.25)];
        assert(actions==8);

        [panel showReading:states[14] reply:YES];
        int before=actions;
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        [scale mouseDragged:Pointer(scale,NSEventTypeLeftMouseDragged,42)];
        assert([scale.accessibilityValue doubleValue]>43 && [scale.accessibilityValue doubleValue]<43.5);
        CheckSelection(panel,custom,43);
        [panel showReading:states[14] reply:NO];
        assert([scale.accessibilityValue doubleValue]<43.5 && actions==before);
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,42)];
        assert(lastAction==4 && lastThreshold==43 && actions==before+1);
        [panel showReading:states[14] reply:YES];
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,90)];
        [panel showReading:states[8] reply:NO];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,42)];
        assert(actions==before+1);
        [panel showReading:states[1] reply:YES];
        NSEvent *escape=[NSEvent keyEventWithType:NSEventTypeKeyDown location:NSZeroPoint
            modifierFlags:0 timestamp:0 windowNumber:w.windowNumber context:nil
            characters:@"\x1b" charactersIgnoringModifiers:@"\x1b" isARepeat:NO keyCode:53];
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        [panel keyDown:escape];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,130)];
        assert(actions==before+1);
        CheckSelection(panel,cool,50);
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        CheckSelection(panel,custom,46);
        [panel setVisible:NO];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,130)];
        assert(actions==before+1 && Animations(panel.layer)==0);
        [panel setVisible:YES];
        CheckSelection(panel,cool,50);
        assert([scale.accessibilityValue doubleValue]==42);
        [scale setAccessibilityValue:@43.5];
        assert(lastAction==4 && lastThreshold==43.5 && actions==before+2);
        [panel setVisible:NO];
        FBReading rejected=states[1];
        rejected.availability=FBFailed;
        [panel showReading:rejected reply:YES];
        [panel setVisible:YES];
        CheckSelection(panel,nil,50);
        assert(!custom.enabled && [[panel valueForKey:@"shownTag"] isEqualToString:chinese?@"写入失败":@"Write failed"]);
        [panel showReading:states[1] reply:NO];
        CheckSelection(panel,cool,50);
        assert(custom.enabled && actions==before+2);
        // A saved 42° remains custom when deliberately selected. Unlike
        // dragging the preset back to its origin, the button changes mode.
        FBReading savedMinimum=states[1];
        savedMinimum.threshold=42;
        [panel showReading:savedMinimum reply:YES];
        [custom performClick:nil];
        assert(actions==before+3 && lastAction==FBSelectCustom && lastThreshold==42);
        CheckSelection(panel,custom,42);
        [panel showReading:states[6] reply:YES];
        CheckSelection(panel,custom,42);
        // A mode change outside the panel cancels a drag, even with a healthy connection.
        [scale mouseDown:Pointer(scale,NSEventTypeLeftMouseDown,130)];
        [panel showReading:states[11] reply:NO];
        [scale mouseUp:Pointer(scale,NSEventTypeLeftMouseUp,130)];
        CheckSelection(panel,nil,50);
        assert(actions==before+3 && automatic.enabled && cool.enabled && custom.enabled);
        [panel setVisible:NO];
        assert(Animations(panel.layer)==0);
        CheckCoolingTransition(panel,stage);
        printf("Language: %s\n",chinese?"zh":"en");
        puts("PASS: native AppKit rendering, thermal sheen, curved dust, cooling acknowledgement, continuous spin-up and coast, particle size and fade, temperature and continuity, ProMotion, automatic label, cooling 42, saved custom threshold, surge, keyboard, accessibility, drag, pending, reconnect, cleanup");
    }
    return 0;
}
