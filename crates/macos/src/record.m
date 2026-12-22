// ScreenCaptureKit pushes into a one-frame mailbox. The Rust worker pulls
// before encoding so backpressure never drops a reference from an encoded GOP.
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#include <time.h>
#include <stdbool.h>
#import <VideoToolbox/VideoToolbox.h>
#import "screen.h"

typedef struct {
    const uint8_t *bytes;
    size_t len;
    uint64_t pts_ns;
    uint32_t prefix_len;
} ShotoriSample;

@interface ShotoriFrames : NSObject <SCStreamOutput, SCStreamDelegate>
@property(nonatomic, strong) id latest;
@property(nonatomic, strong) dispatch_semaphore_t ready;
@property(nonatomic) int failure;
@end

@implementation ShotoriFrames
- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    @synchronized (self) {
        self.failure = (int)error.code ?: -1;
        dispatch_semaphore_signal(self.ready);
    }
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sample
        ofType:(SCStreamOutputType)type {
    if (type != SCStreamOutputTypeScreen || !CMSampleBufferIsValid(sample) ||
        !CMSampleBufferGetImageBuffer(sample)) return;
    NSArray *items = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sample, false);
    NSDictionary *info = items.firstObject;
    NSNumber *status = info[SCStreamFrameInfoStatus];
    if (!status || status.integerValue != SCFrameStatusComplete) return;
    @synchronized (self) {
        if (!self.latest) dispatch_semaphore_signal(self.ready);
        self.latest = (__bridge id)sample;
    }
}
@end

// The stream holds only the mailbox. No callback captures the worker handle
// or Rust output pointers, even if a start or stop completion arrives late.
@interface ShotoriRecording : NSObject
@property(nonatomic, strong) ShotoriFrames *frames;
@property(nonatomic, strong) SCStream *stream;
@property(nonatomic) VTCompressionSessionRef encoder;
@property(nonatomic, strong) NSData *packet;
@property(nonatomic) uint64_t lastPTS;
@property(nonatomic) uint64_t opened;
@end

static dispatch_time_t deadline(void) {
    return dispatch_time(DISPATCH_TIME_NOW, 5 * NSEC_PER_SEC);
}

@implementation ShotoriRecording
- (void)dealloc {
    if (_stream) {
        dispatch_semaphore_t stopped = dispatch_semaphore_create(0);
        [_stream stopCaptureWithCompletionHandler:^(NSError *error) {
            if (error) NSLog(@"Shotori stream stop: %@", error);
            dispatch_semaphore_signal(stopped);
        }];
        if (dispatch_semaphore_wait(stopped, deadline())) NSLog(@"Shotori stream stop timed out");
    }
    if (_encoder) {
        VTCompressionSessionInvalidate(_encoder);
        CFRelease(_encoder);
    }
}
@end

static int startEncoder(ShotoriRecording *rec, int width, int height, int fps) {
    NSDictionary *spec = @{
        (__bridge NSString *)kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder: @YES
    };
    VTCompressionSessionRef encoder = NULL;
    OSStatus result = VTCompressionSessionCreate(NULL, width, height, kCMVideoCodecType_H264,
        (__bridge CFDictionaryRef)spec, NULL, NULL, NULL, NULL, &encoder);
    if (result) return result;
    rec.encoder = encoder;
    NSDictionary *props = @{
        (__bridge NSString *)kVTCompressionPropertyKey_RealTime: @YES,
        (__bridge NSString *)kVTCompressionPropertyKey_AllowFrameReordering: @NO,
        (__bridge NSString *)kVTCompressionPropertyKey_ProfileLevel:
            (__bridge NSString *)kVTProfileLevel_H264_Main_AutoLevel,
        (__bridge NSString *)kVTCompressionPropertyKey_ExpectedFrameRate: @(fps),
        (__bridge NSString *)kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration: @2
    };
    result = VTSessionSetProperties(encoder, (__bridge CFDictionaryRef)props);
    if (result) return result;
    return VTCompressionSessionPrepareToEncodeFrames(encoder);
}

int shotori_record_open(Screen screen, uint32_t x, uint32_t y, uint32_t width, uint32_t height,
                        uint32_t fps, bool cursor, void **handle) {
    @autoreleasepool {
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        __block SCDisplay *target = nil;
        __block int failure = 0;
        [SCShareableContent getShareableContentExcludingDesktopWindows:NO onScreenWindowsOnly:YES
            completionHandler:^(SCShareableContent *content, NSError *error) {
                failure = (int)error.code;
                for (SCDisplay *display in content.displays) {
                    if (display.displayID == screen.id) target = display;
                }
                dispatch_semaphore_signal(done);
            }];
        if (dispatch_semaphore_wait(done, deadline())) return -2;
        if (failure) return failure;
        uint8_t uuid[16];
        if (!target || !identity(screen.id, uuid) || memcmp(uuid, screen.uuid, sizeof uuid) ||
            target.width != screen.width || target.height != screen.height) return -3;

        ShotoriRecording *rec = [ShotoriRecording new];
        int status = startEncoder(rec, width, height, fps);
        if (status) return status;
        SCStreamConfiguration *config = [SCStreamConfiguration new];
        config.width = width;
        config.height = height;
        // Convert the independently rounded crop back to display points.
        double sx = (double)screen.width / screen.pixels_w;
        double sy = (double)screen.height / screen.pixels_h;
        config.sourceRect = CGRectMake(x * sx, y * sy, width * sx, height * sy);
        config.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
        config.minimumFrameInterval = CMTimeMake(1, fps);
        config.showsCursor = cursor;
        SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:target excludingWindows:@[]];
        rec.frames = [ShotoriFrames new];
        rec.frames.ready = dispatch_semaphore_create(0);
        rec.stream = [[SCStream alloc] initWithFilter:filter configuration:config delegate:rec.frames];
        dispatch_queue_t queue = dispatch_queue_create("shotori.record.frames", DISPATCH_QUEUE_SERIAL);
        NSError *error = nil;
        if (![rec.stream addStreamOutput:rec.frames type:SCStreamOutputTypeScreen
                      sampleHandlerQueue:queue error:&error]) return (int)error.code ?: -4;
        [rec.stream startCaptureWithCompletionHandler:^(NSError *err) {
            failure = (int)err.code;
            dispatch_semaphore_signal(done);
        }];
        if (dispatch_semaphore_wait(done, deadline())) return -5;
        if (failure) return failure;
        rec.opened = clock_gettime_nsec_np(CLOCK_MONOTONIC);
        *handle = (__bridge_retained void *)rec;
        return 0;
    }
}

// Keep parameter sets in-band so the common muxer can initialize avcC from
// the first IDR. CMBlockBuffer may span multiple discontiguous memory blocks.
static int packet(ShotoriRecording *rec, CMSampleBufferRef sample, ShotoriSample *out) {
    CMFormatDescriptionRef format = CMSampleBufferGetFormatDescription(sample);
    CMBlockBufferRef data = CMSampleBufferGetDataBuffer(sample);
    if (!format || !data) return -6;
    size_t count = 0;
    int prefix = 0;
    OSStatus status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        format, 0, NULL, NULL, &count, &prefix);
    if (status) return status;
    if (prefix != 1 && prefix != 2 && prefix != 4) return -7;
    NSMutableData *bytes = [NSMutableData data];
    if (!rec.packet) {
        for (size_t i = 0; i < count; i++) {
            const uint8_t *nal;
            size_t size;
            status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                format, i, &nal, &size, NULL, NULL);
            if (status) return status;
            if (size >= (1ULL << (prefix * 8))) return -8;
            uint32_t length = CFSwapInt32HostToBig((uint32_t)size);
            [bytes appendBytes:(uint8_t *)&length + 4 - prefix length:prefix];
            [bytes appendBytes:nal length:size];
        }
    }
    size_t offset = bytes.length, size = CMBlockBufferGetDataLength(data);
    if (!size || size > SIZE_MAX - offset) return -9;
    [bytes increaseLengthBy:size];
    status = CMBlockBufferCopyDataBytes(data, 0, size, (uint8_t *)bytes.mutableBytes + offset);
    if (status) return status;
    rec.packet = bytes;
    *out = (ShotoriSample){bytes.bytes, bytes.length, rec.lastPTS, (uint32_t)prefix};
    return 0;
}

int shotori_record_poll(void *handle, int64_t timeout, bool force, ShotoriSample *out) {
    @autoreleasepool {
        ShotoriRecording *rec = (__bridge ShotoriRecording *)handle;
        ShotoriFrames *frames = rec.frames;
        if (dispatch_semaphore_wait(frames.ready, dispatch_time(DISPATCH_TIME_NOW, timeout))) {
            if (!rec.packet && clock_gettime_nsec_np(CLOCK_MONOTONIC) - rec.opened > 5 * NSEC_PER_SEC)
                return -10;
            return 0;
        }
        __attribute__((objc_precise_lifetime)) id input;
        @synchronized (frames) {
            if (frames.failure) return frames.failure;
            input = frames.latest;
            frames.latest = nil;
        }
        CMSampleBufferRef sample = (__bridge CMSampleBufferRef)input;
        CMTime pts = CMSampleBufferGetPresentationTimeStamp(sample);
        if (!CMTIME_IS_NUMERIC(pts)) return -11;
        int64_t ns = CMTimeConvertScale(pts, NSEC_PER_SEC, kCMTimeRoundingMethod_Default).value;
        if (ns < 0 || (rec.packet && (uint64_t)ns <= rec.lastPTS)) return -12;
        rec.lastPTS = (uint64_t)ns;
        NSDictionary *props = force ? @{(__bridge NSString *)kVTEncodeFrameOptionKey_ForceKeyFrame: @YES} : nil;
        __block id result = nil;
        __block OSStatus failure = 0;
        dispatch_semaphore_t done = dispatch_semaphore_create(0);
        OSStatus status = VTCompressionSessionEncodeFrameWithOutputHandler(rec.encoder,
            CMSampleBufferGetImageBuffer(sample), pts, kCMTimeInvalid, (__bridge CFDictionaryRef)props,
            NULL, ^(OSStatus code, VTEncodeInfoFlags flags, CMSampleBufferRef encoded) {
                failure = code;
                result = (__bridge id)encoded;
                dispatch_semaphore_signal(done);
            });
        if (status) return status;
        // There is only one in-flight encode. Flush delayed output before
        // returning so Finish never races a pending reference frame.
        status = VTCompressionSessionCompleteFrames(rec.encoder, pts);
        if (status) return status;
        if (dispatch_semaphore_wait(done, deadline())) return -13;
        if (failure) return failure;
        if (!result) return -14;
        return packet(rec, (__bridge CMSampleBufferRef)result, out);
    }
}

void shotori_record_close(void *handle) {
    @autoreleasepool {
        CFRelease(handle);
    }
}
