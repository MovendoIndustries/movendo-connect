#import <dispatch/dispatch.h>
#import <CoreLocation/CoreLocation.h>
extern void movendo_fix(double,double,double);
@interface MapLocation : NSObject <CLLocationManagerDelegate>
@property(nonatomic,strong) CLLocationManager *manager;
@end
static MapLocation *current;
@implementation MapLocation
- (void)locationManagerDidChangeAuthorization:(CLLocationManager *)manager {
    switch (manager.authorizationStatus) {
        case kCLAuthorizationStatusNotDetermined: [manager requestWhenInUseAuthorization]; break;
        case kCLAuthorizationStatusAuthorizedAlways:
        case kCLAuthorizationStatusAuthorizedWhenInUse: [manager requestLocation]; break;
        default: movendo_fix(0,0,-1); current=nil;
    }
}
- (void)locationManager:(CLLocationManager *)manager didUpdateLocations:(NSArray<CLLocation *> *)locations {
    CLLocation *p=locations.lastObject;
    movendo_fix(p.coordinate.longitude,p.coordinate.latitude,p && p.horizontalAccuracy>=0 ? -p.timestamp.timeIntervalSinceNow : -1);
    current=nil;
}
- (void)locationManager:(CLLocationManager *)manager didFailWithError:(NSError *)error {
    movendo_fix(0,0,-1);
    current=nil;
}
@end
void movendo_locate(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        current=[MapLocation new];
        current.manager=[CLLocationManager new];
        current.manager.desiredAccuracy=kCLLocationAccuracyHundredMeters;
        current.manager.delegate=current;
    });
}
