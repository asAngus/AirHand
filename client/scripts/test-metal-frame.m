// 在仓库根目录运行，需要支持 Metal 的 Mac，无需窗口或远程连接。
/*
mkdir -p target
xcrun clang -fobjc-arc -fblocks -O2 client/scripts/test-metal-frame.m -framework AppKit -framework CoreMedia \
  -framework CoreVideo -framework Metal -framework MetalPerformanceShaders -framework QuartzCore \
  -framework VideoToolbox -framework CoreImage -framework ImageIO -o target/airhand-test-frame && target/airhand-test-frame
*/
#import "../src-tauri/src/metal/player.m"

// 用实际的纹理和编码器，截留完成回调，确定性地重现播放器先关闭的顺序。
@interface HeldCommands : NSObject
@property(nonatomic, strong) id<MTLCommandBuffer> real;
@property(nonatomic, copy) MTLCommandBufferHandler completion;
@end

@implementation HeldCommands
- (id)commandBuffer { return self; }
- (id<MTLRenderCommandEncoder>)renderCommandEncoderWithDescriptor:(MTLRenderPassDescriptor *)d {
    return [_real renderCommandEncoderWithDescriptor:d];
}
- (void)addCompletedHandler:(MTLCommandBufferHandler)handler { self.completion = handler; }
- (void)presentDrawable:(id<MTLDrawable>)drawable { (void)drawable; }
- (void)commit {}
@end

// 模拟带底部补边的 NV12 解码帧。上半亮、下半暗，捕获后同时验证方向和尺寸。
static BOOL snapshotTest(size_t w, size_t h, size_t previewW, size_t previewH, OSType format) {
    NSDictionary *attrs = @{(__bridge id)kCVPixelBufferIOSurfacePropertiesKey: @{}};
    CVPixelBufferRef frame = NULL;
    if (CVPixelBufferCreate(NULL, w, h + 16, format, (__bridge CFDictionaryRef)attrs, &frame)
            != kCVReturnSuccess) return NO;
    if (CVPixelBufferLockBaseAddress(frame, 0) != kCVReturnSuccess) {
        CVPixelBufferRelease(frame);
        return NO;
    }
    uint8_t *y = CVPixelBufferGetBaseAddressOfPlane(frame, 0);
    size_t step = CVPixelBufferGetBytesPerRowOfPlane(frame, 0);
    memset(y, 220, step * h / 2);
    memset(y + step * h / 2, 32, step * h / 2);
    memset(y + step * h, 235, step * 16);
    memset(CVPixelBufferGetBaseAddressOfPlane(frame, 1), 128,
           CVPixelBufferGetBytesPerRowOfPlane(frame, 1) * CVPixelBufferGetHeightOfPlane(frame, 1));
    CVPixelBufferUnlockBaseAddress(frame, 0);
    BOOL rejected = !ah_metal_snapshot(frame, 0, h) && !ah_metal_snapshot(frame, w + 1, h);
    NSData *jpeg = CFBridgingRelease(ah_metal_snapshot(frame, w, h));
    CVPixelBufferRelease(frame);
    if (!rejected || jpeg.length < 2 || ((const uint8_t *)jpeg.bytes)[0] != 0xff ||
            ((const uint8_t *)jpeg.bytes)[1] != 0xd8) return NO;
    NSBitmapImageRep *decoded = [NSBitmapImageRep imageRepWithData:jpeg];
    if (!decoded || decoded.pixelsWide != (NSInteger)previewW || decoded.pixelsHigh != (NSInteger)previewH)
        return NO;
    CGFloat top = [[decoded colorAtX:previewW / 2 y:previewH / 4] colorUsingColorSpace:NSColorSpace.sRGBColorSpace].redComponent;
    CGFloat bottom = [[decoded colorAtX:previewW / 2 y:previewH - 3] colorUsingColorSpace:NSColorSpace.sRGBColorSpace].redComponent;
    printf("snapshot %zux%zu -> %zux%zu, %lu bytes, top=%.2f bottom=%.2f\n",
           w, h, previewW, previewH, (unsigned long)jpeg.length, top, bottom);
    return top > 0.7 && bottom < 0.3;
}

int main(void) {
    @autoreleasepool {
        if (ah_metal_snapshot(NULL, 10, 10) ||
            !snapshotTest(1920, 1080, 480, 270, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange) ||
            !snapshotTest(1080, 1920, 152, 270, kCVPixelFormatType_420YpCbCr8BiPlanarFullRange) ||
            !snapshotTest(156, 96, 156, 96, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange)) return 6;
        AHMetalPlayer *player = [AHMetalPlayer new];
        player->layer = [CAMetalLayer layer];
        player->layer.device = MTLCreateSystemDefaultDevice();
        player->layer.pixelFormat = MTLPixelFormatBGRA8Unorm;
        void *p = (__bridge_retained void *)player;
        NSData *shader = [NSData dataWithContentsOfFile:@"client/src-tauri/src/metal/video.metal"];
        if (!shader || !ah_metal_prepare(p, shader.bytes, shader.length)) return 2;
        HeldCommands *held = [HeldCommands new];
        held.real = [player->queue commandBuffer];
        player->queue = (id<MTLCommandQueue>)held;
        NSDictionary *attrs = @{(__bridge id)kCVPixelBufferIOSurfacePropertiesKey: @{},
                                (__bridge id)kCVPixelBufferMetalCompatibilityKey: @YES};
        CVPixelBufferRef pixel = NULL;
        if (CVPixelBufferCreate(NULL, 128, 128, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
                (__bridge CFDictionaryRef)attrs, &pixel) != kCVReturnSuccess) return 3;

        // 测试额外持有缓存，即使旧实现提前释放也只会断言失败，不会访问悬空指针。
        CVMetalTextureCacheRef cache = (CVMetalTextureCacheRef)CFRetain(player->cache);
        CFIndex baseline = CFGetRetainCount(cache);
        // 目标尺寸为零时，创建完纹理就提前返回，不应泄漏缓存引用。
        if (ah_metal_draw(p, pixel, 128, 128) || CFGetRetainCount(cache) != baseline) return 4;
        player->target = CGSizeMake(128, 128);
        if (!ah_metal_draw(p, pixel, 128, 128) || !held.completion) return 5;
        CVPixelBufferRelease(pixel);
        ah_metal_close(p);
        CFIndex pending = CFGetRetainCount(cache);
        held.completion(held.real);
        held.completion = nil;
        CFIndex released = CFGetRetainCount(cache);
        CFRelease(cache);
        printf("cache refs: open=%ld, closed with pending frame=%ld, reclaimed=%ld\n",
               baseline, pending, released);
        return pending >= baseline && released == baseline - 1 ? 0 : 1;
    }
}
