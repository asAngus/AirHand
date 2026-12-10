#pragma once

#include <cstdint>
#include <deque>
#include <functional>
#include <mutex>
#include <string>
#include <vector>

#include <multimedia/player_framework/native_avcodec_base.h>
#include <multimedia/player_framework/native_avcodec_videodecoder.h>
#include <native_window/external_window.h>

namespace airhand {

struct EncodedVideoFrame {
    uint32_t seq = 0;
    bool key = false;
    int codec = 0; // 0: H264, 1: H265, 2: AV1
    int width = 0;
    int height = 0;
    int64_t ptsUs = 0;
    std::vector<uint8_t> data;
};

class VideoDecoder {
public:
    using KeyframeCallback = std::function<void()>;
    using StatsCallback = std::function<void(int codec, int width, int height, const std::string &mime)>;
    using ErrorCallback = std::function<void(const std::string &msg)>;

    VideoDecoder(KeyframeCallback onKeyframe, StatsCallback onStats, ErrorCallback onError);
    ~VideoDecoder();

    VideoDecoder(const VideoDecoder &) = delete;
    VideoDecoder &operator=(const VideoDecoder &) = delete;

    void AttachSurface(uint64_t surfaceId);
    void DetachSurface();
    void SubmitFrame(EncodedVideoFrame frame);
    void ResetStream();

private:
    static void OnError(OH_AVCodec *codec, int32_t errorCode, void *userData);
    static void OnStreamChanged(OH_AVCodec *codec, OH_AVFormat *format, void *userData);
    static void OnNeedInputBuffer(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData);
    static void OnNewOutputBuffer(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData);

    bool ConfigureLocked(int codec, int width, int height);
    void DestroyCodecLocked();
    void FeedLocked();
    void RequestKeyframeLocked(bool force);
    static const char *MimeForCodec(int codec);

    KeyframeCallback onKeyframe_;
    StatsCallback onStats_;
    ErrorCallback onError_;

    std::mutex mutex_;
    OHNativeWindow *window_ = nullptr;
    OH_AVCodec *codec_ = nullptr;
    int activeCodec_ = -1;
    int activeWidth_ = 0;
    int activeHeight_ = 0;
    bool needKeyframe_ = true;
    int64_t lastKeyframeReqMs_ = 0;
    bool destroyed_ = false;

    std::deque<EncodedVideoFrame> frames_;
    struct InputSlot {
        uint32_t index;
        OH_AVBuffer *buffer;
    };
    std::deque<InputSlot> freeInputs_;
};

} // namespace airhand
