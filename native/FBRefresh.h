#pragma once
#import <Cocoa/Cocoa.h>
#import <QuartzCore/QuartzCore.h>
#import <math.h>

// Let Core Animation pace the animation. Fixed-rate displays and displays
// with incomplete mode information retain the system default.
static inline CAFrameRateRange FBRefreshRange(NSInteger peak, NSTimeInterval longestInterval) {
    if (peak <= 0 || !(longestInterval > 0) || !isfinite(longestInterval))
        return CAFrameRateRangeDefault;
    float low = round(1.0 / longestInterval);
    if (low < 1 || low >= peak) return CAFrameRateRangeDefault;
    return CAFrameRateRangeMake(low, peak, peak);
}

static inline CAFrameRateRange FBRefreshForView(NSView *view) {
    NSScreen *screen = view.window.screen ?: NSScreen.mainScreen;
    return FBRefreshRange(screen.maximumFramesPerSecond, screen.maximumRefreshInterval);
}
