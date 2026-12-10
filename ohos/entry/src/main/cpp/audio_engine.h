#pragma once

#include <atomic>
#include <cstdint>
#include <deque>
#include <mutex>
#include <vector>

#include <multimedia/player_framework/native_avcodec_audiocodec.h>
#include <multimedia/player_framework/native_avcodec_base.h>
#include <ohaudio/native_audiorenderer.h>
#include <ohaudio/native_audiostreambuilder.h>

namespace airhand {

struct OpusPacket {
    int64_t ptsUs = 0;
    bool start = false;
    std::vector<uint8_t> data;
};

class AudioEngine {
public:
    AudioEngine() = default;
    ~AudioEngine();

    AudioEngine(const AudioEngine &) = delete;
    AudioEngine &operator=(const AudioEngine &) = delete;

    void SetEnabled(bool enabled);
    void SubmitOpus(OpusPacket packet);
    void Reset();

private:
    static void OnCodecError(OH_AVCodec *codec, int32_t errorCode, void *userData);
    static void OnCodecStreamChanged(OH_AVCodec *codec, OH_AVFormat *format, void *userData);
    static void OnCodecNeedInput(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData);
    static void OnCodecNewOutput(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData);
    static OH_AudioData_Callback_Result OnWriteAudio(
        OH_AudioRenderer *renderer, void *userData, void *audioData, int32_t audioDataSize);

    void StartLocked();
    void StopLocked();
    void FeedCodecLocked();

    std::mutex mutex_;
    bool enabled_ = false;
    bool unavailable_ = false;
    std::atomic<bool> destroyed_{false};

    OH_AVCodec *audioDec_ = nullptr;
    OH_AudioStreamBuilder *builder_ = nullptr;
    OH_AudioRenderer *renderer_ = nullptr;

    std::deque<OpusPacket> packets_;
    struct InputSlot {
        uint32_t index;
        OH_AVBuffer *buffer;
    };
    std::deque<InputSlot> freeInputs_;

    std::mutex pcmMutex_;
    std::deque<uint8_t> pcmRing_;
};

} // namespace airhand
