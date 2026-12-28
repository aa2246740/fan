#import <Cocoa/Cocoa.h>

NS_ASSUME_NONNULL_BEGIN

/// The small A2442 side-profile stage used by FanBar's popover.
///
/// The view owns only presentation layers. It never talks to FanBar's socket,
/// does not poll hardware, and uses Core Animation for the optional airflow
/// motion so an open popover does not need a CPU render loop.
@interface FBStage : NSView

/// Updates the rendered thermal state. A non-finite temperature or a non-finite,
/// zero RPM hides all particles. `surge` selects the longer, faster plume.
/// `animated` enables only Core Animation layer animations.
- (void)updateTemperature:(double)celsius
                       rpm:(double)rpm
                    surge:(BOOL)surge
                      dark:(BOOL)dark
                  animated:(BOOL)animated;

/// Removes all repeating airflow animations while leaving the latest still
/// frame intact. Call this when the popover closes or Reduce Motion is active.
- (void)stopAnimations;

@end

NS_ASSUME_NONNULL_END
