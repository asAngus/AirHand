#include "video_decoder.h"

#include <chrono>
#include <cstring>

#include <hilog/log.h>
#include <multimedia/player_framework/native_avbuffer.h>
#include <multimedia/player_framework/native_avformat.h>
#include <native_window/external_window.h>

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x0420
#define LOG_TAG "AirhandVideo"

namespace airhand {

namespace {
int64_t NowMs() {
    using namespace std::chrono;
    return duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count();
}
} // namespace

VideoDecoder::VideoDecoder(KeyframeCallback onKeyframe, StatsCallback onStats, ErrorCallback onError)
    : onKeyframe_(std::move(onKeyframe)),
      onStats_(std::move(onStats)),
      onError_(std::move(onError)) {}

VideoDecoder::~VideoDecoder() {
    std::lock_guard<std::mutex> lock(mutex_);
    destroyed_ = true;
    DestroyCodecLocked();
    if (window_ != nullptr) {
        OH_NativeWindow_DestroyNativeWindow(window_);
        window_ = nullptr;
    }
    frames_.clear();
    freeInputs_.clear();
}

const char *VideoDecoder::MimeForCodec(int codec) {
    switch (codec) {
        case 1:
            return OH_AVCODEC_MIMETYPE_VIDEO_HEVC;
        case 2:
            return "video/av01";
        default:
            return OH_AVCODEC_MIMETYPE_VIDEO_AVC;
    }
}

void VideoDecoder::AttachSurface(uint64_t surfaceId) {
    OHNativeWindow *next = nullptr;
    int32_t ret = OH_NativeWindow_CreateNativeWindowFromSurfaceId(surfaceId, &next);
    if (ret != 0 || next == nullptr) {
        OH_LOG_ERROR(LOG_APP, "CreateNativeWindowFromSurfaceId failed: %{public}d", ret);
        if (onError_) {
            onError_("Failed to attach XComponent surface");
        }
        return;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (destroyed_) {
        OH_NativeWindow_DestroyNativeWindow(next);
        return;
    }
    DestroyCodecLocked();
    if (window_ != nullptr) {
        OH_NativeWindow_DestroyNativeWindow(window_);
    }
    OH_NativeWindow_NativeWindowSetScalingModeV2(next, OH_SCALING_MODE_SCALE_TO_WINDOW_V2);
    window_ = next;
    frames_.clear();
    needKeyframe_ = true;
    RequestKeyframeLocked(true);
}

void VideoDecoder::DetachSurface() {
    std::lock_guard<std::mutex> lock(mutex_);
    DestroyCodecLocked();
    if (window_ != nullptr) {
        OH_NativeWindow_DestroyNativeWindow(window_);
        window_ = nullptr;
    }
    frames_.clear();
    needKeyframe_ = true;
}

void VideoDecoder::ResetStream() {
    std::lock_guard<std::mutex> lock(mutex_);
    DestroyCodecLocked();
    frames_.clear();
    needKeyframe_ = true;
}

void VideoDecoder::SubmitFrame(EncodedVideoFrame frame) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (destroyed_ || window_ == nullptr) {
        return;
    }
    if (frame.width <= 0 || frame.height <= 0 || frame.data.empty()) {
        return;
    }

    bool sizeChanged = (codec_ != nullptr) &&
        (activeCodec_ != frame.codec || activeWidth_ != frame.width || activeHeight_ != frame.height);
    if (sizeChanged) {
        DestroyCodecLocked();
        frames_.clear();
        needKeyframe_ = true;
    }

    if (needKeyframe_) {
        if (!frame.key) {
            RequestKeyframeLocked(false);
            return;
        }
        needKeyframe_ = false;
    }

    if (codec_ == nullptr) {
        if (!ConfigureLocked(frame.codec, frame.width, frame.height)) {
            needKeyframe_ = true;
            RequestKeyframeLocked(false);
            return;
        }
    }

    // 避免积压延迟：未及时喂入的旧非关键帧队列过长时丢掉并请求新关键帧
    if (frames_.size() >= 16) {
        frames_.clear();
        needKeyframe_ = true;
        if (!frame.key) {
            RequestKeyframeLocked(true);
            return;
        }
        needKeyframe_ = false;
    }

    frames_.push_back(std::move(frame));
    FeedLocked();
}

bool VideoDecoder::ConfigureLocked(int codec, int width, int height) {
    if (window_ == nullptr) {
        return false;
    }
    const char *mime = MimeForCodec(codec);
    OH_AVCodec *dec = OH_VideoDecoder_CreateByMime(mime);
    if (dec == nullptr) {
        OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_CreateByMime failed for %{public}s", mime);
        if (onError_) {
            onError_(std::string("Unsupported video decoder: ") + mime);
        }
        return false;
    }

    OH_AVCodecCallback cb = {
        .onError = &VideoDecoder::OnError,
        .onStreamChanged = &VideoDecoder::OnStreamChanged,
        .onNeedInputBuffer = &VideoDecoder::OnNeedInputBuffer,
        .onNewOutputBuffer = &VideoDecoder::OnNewOutputBuffer,
    };
    if (OH_VideoDecoder_RegisterCallback(dec, cb, this) != AV_ERR_OK) {
        OH_VideoDecoder_Destroy(dec);
        return false;
    }

    OH_AVFormat *fmt = OH_AVFormat_CreateVideoFormat(mime, width, height);
    if (fmt == nullptr) {
        OH_VideoDecoder_Destroy(dec);
        return false;
    }
    OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_PIXEL_FORMAT, AV_PIXEL_FORMAT_NV12);
#ifdef OH_MD_KEY_VIDEO_ENABLE_LOW_LATENCY
    OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_VIDEO_ENABLE_LOW_LATENCY, 1);
#endif
    int32_t cfgRet = OH_VideoDecoder_Configure(dec, fmt);
    OH_AVFormat_Destroy(fmt);
    if (cfgRet != AV_ERR_OK) {
        OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_Configure failed: %{public}d", cfgRet);
        OH_VideoDecoder_Destroy(dec);
        return false;
    }

    if (OH_VideoDecoder_SetSurface(dec, window_) != AV_ERR_OK) {
        OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_SetSurface failed");
        OH_VideoDecoder_Destroy(dec);
        return false;
    }
    if (OH_VideoDecoder_Prepare(dec) != AV_ERR_OK || OH_VideoDecoder_Start(dec) != AV_ERR_OK) {
        OH_LOG_ERROR(LOG_APP, "OH_VideoDecoder_Start failed");
        OH_VideoDecoder_Destroy(dec);
        return false;
    }

    codec_ = dec;
    activeCodec_ = codec;
    activeWidth_ = width;
    activeHeight_ = height;
    freeInputs_.clear();

    if (onStats_) {
        onStats_(codec, width, height, mime);
    }
    return true;
}

void VideoDecoder::DestroyCodecLocked() {
    freeInputs_.clear();
    if (codec_ != nullptr) {
        OH_AVCodec *old = codec_;
        codec_ = nullptr;
        OH_VideoDecoder_Stop(old);
        OH_VideoDecoder_Destroy(old);
    }
    activeCodec_ = -1;
    activeWidth_ = 0;
    activeHeight_ = 0;
}

void VideoDecoder::FeedLocked() {
    while (codec_ != nullptr && !frames_.empty() && !freeInputs_.empty()) {
        InputSlot slot = freeInputs_.front();
        EncodedVideoFrame frame = std::move(frames_.front());

        uint8_t *dst = OH_AVBuffer_GetAddr(slot.buffer);
        int32_t cap = OH_AVBuffer_GetCapacity(slot.buffer);
        if (dst == nullptr || cap < static_cast<int32_t>(frame.data.size())) {
            OH_LOG_WARN(LOG_APP, "Input buffer capacity %{public}d < frame size %{public}zu", cap, frame.data.size());
            frames_.pop_front();
            needKeyframe_ = true;
            RequestKeyframeLocked(true);
            continue;
        }

        std::memcpy(dst, frame.data.data(), frame.data.size());
        OH_AVCodecBufferAttr attr{};
        attr.pts = frame.ptsUs;
        attr.size = static_cast<int32_t>(frame.data.size());
        attr.offset = 0;
        attr.flags = frame.key ? AVCODEC_BUFFER_FLAGS_SYNC_FRAME : AVCODEC_BUFFER_FLAGS_NONE;
        OH_AVBuffer_SetBufferAttr(slot.buffer, &attr);

        freeInputs_.pop_front();
        frames_.pop_front();

        int32_t ret = OH_VideoDecoder_PushInputBuffer(codec_, slot.index);
        if (ret != AV_ERR_OK) {
            OH_LOG_WARN(LOG_APP, "PushInputBuffer failed: %{public}d", ret);
            DestroyCodecLocked();
            needKeyframe_ = true;
            RequestKeyframeLocked(true);
            return;
        }
    }
}

void VideoDecoder::RequestKeyframeLocked(bool force) {
    int64_t now = NowMs();
    if (!force && now - lastKeyframeReqMs_ < 800) {
        return;
    }
    lastKeyframeReqMs_ = now;
    if (onKeyframe_) {
        onKeyframe_();
    }
}

void VideoDecoder::OnError(OH_AVCodec *codec, int32_t errorCode, void *userData) {
    auto *self = static_cast<VideoDecoder *>(userData);
    if (self == nullptr) {
        return;
    }
    OH_LOG_ERROR(LOG_APP, "VideoDecoder error callback: %{public}d", errorCode);
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->destroyed_ || self->codec_ != codec) {
        return;
    }
    self->DestroyCodecLocked();
    self->frames_.clear();
    self->needKeyframe_ = true;
    self->RequestKeyframeLocked(true);
}

void VideoDecoder::OnStreamChanged(OH_AVCodec *codec, OH_AVFormat *format, void *userData) {
    auto *self = static_cast<VideoDecoder *>(userData);
    if (self == nullptr || format == nullptr) {
        return;
    }
    int32_t w = 0;
    int32_t h = 0;
    int32_t picW = 0;
    int32_t picH = 0;
    OH_AVFormat_GetIntValue(format, OH_MD_KEY_WIDTH, &w);
    OH_AVFormat_GetIntValue(format, OH_MD_KEY_HEIGHT, &h);
    OH_AVFormat_GetIntValue(format, OH_MD_KEY_VIDEO_PIC_WIDTH, &picW);
    OH_AVFormat_GetIntValue(format, OH_MD_KEY_VIDEO_PIC_HEIGHT, &picH);
    int32_t outW = picW > 0 ? picW : w;
    int32_t outH = picH > 0 ? picH : h;
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->destroyed_ || self->codec_ != codec) {
        return;
    }
    if (self->window_ != nullptr) {
        OH_NativeWindow_NativeWindowSetScalingModeV2(self->window_, OH_SCALING_MODE_SCALE_TO_WINDOW_V2);
    }
    OH_LOG_INFO(LOG_APP, "StreamChanged wh=%{public}dx%{public}d pic=%{public}dx%{public}d", w, h, picW, picH);
    if (outW > 0 && outH > 0 && self->onStats_) {
        self->onStats_(self->activeCodec_, outW, outH, MimeForCodec(self->activeCodec_));
    }
}

void VideoDecoder::OnNeedInputBuffer(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData) {
    auto *self = static_cast<VideoDecoder *>(userData);
    if (self == nullptr || buffer == nullptr) {
        return;
    }
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->destroyed_ || self->codec_ != codec) {
        return;
    }
    self->freeInputs_.push_back({index, buffer});
    self->FeedLocked();
}

void VideoDecoder::OnNewOutputBuffer(OH_AVCodec *codec, uint32_t index, OH_AVBuffer * /*buffer*/, void *userData) {
    auto *self = static_cast<VideoDecoder *>(userData);
    if (self == nullptr) {
        return;
    }
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->destroyed_ || self->codec_ != codec) {
        return;
    }
    OH_VideoDecoder_RenderOutputBuffer(codec, index);
}

} // namespace airhand
