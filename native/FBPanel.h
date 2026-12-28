#import <Cocoa/Cocoa.h>
#import <stdbool.h>

// UI thread only. See src/ui.rs for the Rust half of this interface.
typedef void (*FBAction)(int32_t, double);
typedef NS_ENUM(int32_t, FBMode) { FBUnknown, FBAutomatic, FBCooling, FBExternal, FBSystem, FBCustom=5 };
// Commands share the callback, but have different IDs from the reported modes.
typedef NS_ENUM(int32_t, FBPanelAction) {
    FBRefresh=0, FBSelectAutomatic=1, FBSelectCooling=2, FBSelectCustom=3, FBEditCustom=4
};
typedef NS_ENUM(int32_t, FBAvailability) { FBReady, FBReconnecting, FBMonitor, FBUnavailable, FBFailed };
typedef struct {
    double temperature, rpm, threshold; // threshold always holds the saved custom value
    FBMode mode;
    FBAvailability availability;
    bool surge;
    double targetRPM; // confirmed Helper target, zero when unavailable
} FBReading;

// Resolve the menu and popover language once, when the UI starts.
bool FBPrefersChinese(void);
void FBInstall(void *button, void *menu, FBAction action);
void FBDisplay(double temperature, double rpm, double threshold, int32_t mode,
               int32_t availability, bool surge, bool reply, double targetRPM);

@interface FBPanel : NSView
@property(nonatomic) FBAction action;
- (void)showReading:(FBReading)reading reply:(BOOL)reply;
- (void)setVisible:(BOOL)visible;
@end
