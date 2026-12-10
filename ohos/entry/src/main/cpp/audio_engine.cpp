#include "audio_engine.h"

#include <algorithm>
#include <cstring>

#include <hilog/log.h>
#include <multimedia/player_framework/native_avbuffer.h>
#include <multimedia/player_framework/native_avformat.h>

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x0420
#define LOG_TAG "AirhandAudio"

namespace airhand {

namespace {
constexpr uint32_t SAMPLE_RATE = 48000;
constexpr uint32_t CHANNELS = 2;
constexpr size_t MAX_PCM_RING_BYTES = SAMPLE_RATE * CHANNELS * sizeof(int16_t) / 2; // 500ms cap
} // namespace

AudioEngine::~AudioEngine() {
    destroyed_.store(true);
    std::lock_guard<std::mutex> lock(mutex_);
    StopLocked();
}

void AudioEngine::SetEnabled(bool enabled) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (enabled_ == enabled) {
        return;
    }
    enabled_ = enabled;
    if (!enabled) {
        StopLocked();
    } else if (!destroyed_.load() && !unavailable_) {
        StartLocked();
    }
}

void AudioEngine::Reset() {
    std::lock_guard<std::mutex> lock(mutex_);
    bool wasEnabled = enabled_;
    StopLocked();
    if (wasEnabled && !destroyed_.load() && !unavailable_) {
        StartLocked();
    }
}

void AudioEngine::SubmitOpus(OpusPacket packet) {
    std::lock_guard<std::mutex> lock(mutex_);
    if (!enabled_ || destroyed_.load() || unavailable_ || packet.data.empty()) {
        return;
    }
    if (audioDec_ == nullptr) {
        StartLocked();
        if (audioDec_ == nullptr) {
            return;
        }
    }
    if (packets_.size() >= 32) {
        packets_.pop_front();
    }
    packets_.push_back(std::move(packet));
    FeedCodecLocked();
}

void AudioEngine::StartLocked() {
    if (audioDec_ != nullptr) {
        return;
    }
    OH_AVCodec *dec = OH_AudioCodec_CreateByMime("audio/opus", false);
    if (dec == nullptr) {
        OH_LOG_WARN(LOG_APP, "OH_AudioCodec_CreateByMime(audio/opus) unavailable on this device");
        unavailable_ = true;
        return;
    }

    OH_AVCodecCallback cb = {
        .onError = &AudioEngine::OnCodecError,
        .onStreamChanged = &AudioEngine::OnCodecStreamChanged,
        .onNeedInputBuffer = &AudioEngine::OnCodecNeedInput,
        .onNewOutputBuffer = &AudioEngine::OnCodecNewOutput,
    };
    if (OH_AudioCodec_RegisterCallback(dec, cb, this) != AV_ERR_OK) {
        OH_AudioCodec_Destroy(dec);
        return;
    }

    OH_AVFormat *fmt = OH_AVFormat_Create();
    OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUD_SAMPLE_RATE, SAMPLE_RATE);
    OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUD_CHANNEL_COUNT, CHANNELS);
    OH_AVFormat_SetIntValue(fmt, OH_MD_KEY_AUDIO_SAMPLE_FORMAT, SAMPLE_S16LE);
    int32_t cfgRet = OH_AudioCodec_Configure(dec, fmt);
    OH_AVFormat_Destroy(fmt);
    if (cfgRet != AV_ERR_OK || OH_AudioCodec_Prepare(dec) != AV_ERR_OK || OH_AudioCodec_Start(dec) != AV_ERR_OK) {
        OH_LOG_WARN(LOG_APP, "Opus AudioCodec start failed: %{public}d", cfgRet);
        OH_AudioCodec_Destroy(dec);
        return;
    }

    OH_AudioStreamBuilder *builder = nullptr;
    if (OH_AudioStreamBuilder_Create(&builder, AUDIOSTREAM_TYPE_RENDERER) != AUDIOSTREAM_SUCCESS || builder == nullptr) {
        OH_AudioCodec_Stop(dec);
        OH_AudioCodec_Destroy(dec);
        return;
    }
    OH_AudioStreamBuilder_SetSamplingRate(builder, SAMPLE_RATE);
    OH_AudioStreamBuilder_SetChannelCount(builder, CHANNELS);
    OH_AudioStreamBuilder_SetSampleFormat(builder, AUDIOSTREAM_SAMPLE_S16LE);
    OH_AudioStreamBuilder_SetEncodingType(builder, AUDIOSTREAM_ENCODING_TYPE_RAW);
    OH_AudioStreamBuilder_SetRendererInfo(builder, AUDIOSTREAM_USAGE_MUSIC);
    OH_AudioStreamBuilder_SetLatencyMode(builder, AUDIOSTREAM_LATENCY_MODE_FAST);
    OH_AudioStreamBuilder_SetRendererWriteDataCallback(builder, &AudioEngine::OnWriteAudio, this);

    OH_AudioRenderer *renderer = nullptr;
    if (OH_AudioStreamBuilder_GenerateRenderer(builder, &renderer) != AUDIOSTREAM_SUCCESS || renderer == nullptr) {
        OH_AudioStreamBuilder_Destroy(builder);
        OH_AudioCodec_Stop(dec);
        OH_AudioCodec_Destroy(dec);
        return;
    }
    if (OH_AudioRenderer_Start(renderer) != AUDIOSTREAM_SUCCESS) {
        OH_AudioRenderer_Release(renderer);
        OH_AudioStreamBuilder_Destroy(builder);
        OH_AudioCodec_Stop(dec);
        OH_AudioCodec_Destroy(dec);
        return;
    }

    audioDec_ = dec;
    builder_ = builder;
    renderer_ = renderer;
}

void AudioEngine::StopLocked() {
    packets_.clear();
    freeInputs_.clear();
    if (renderer_ != nullptr) {
        OH_AudioRenderer_Stop(renderer_);
        OH_AudioRenderer_Release(renderer_);
        renderer_ = nullptr;
    }
    if (builder_ != nullptr) {
        OH_AudioStreamBuilder_Destroy(builder_);
        builder_ = nullptr;
    }
    if (audioDec_ != nullptr) {
        OH_AudioCodec_Stop(audioDec_);
        OH_AudioCodec_Destroy(audioDec_);
        audioDec_ = nullptr;
    }
    std::lock_guard<std::mutex> pcmLock(pcmMutex_);
    pcmRing_.clear();
}

void AudioEngine::FeedCodecLocked() {
    while (audioDec_ != nullptr && !packets_.empty() && !freeInputs_.empty()) {
        InputSlot slot = freeInputs_.front();
        OpusPacket packet = std::move(packets_.front());
        uint8_t *dst = OH_AVBuffer_GetAddr(slot.buffer);
        int32_t cap = OH_AVBuffer_GetCapacity(slot.buffer);
        if (dst == nullptr || cap < static_cast<int32_t>(packet.data.size())) {
            packets_.pop_front();
            continue;
        }
        std::memcpy(dst, packet.data.data(), packet.data.size());
        OH_AVCodecBufferAttr attr{};
        attr.pts = packet.ptsUs;
        attr.size = static_cast<int32_t>(packet.data.size());
        attr.offset = 0;
        attr.flags = AVCODEC_BUFFER_FLAGS_NONE;
        OH_AVBuffer_SetBufferAttr(slot.buffer, &attr);

        freeInputs_.pop_front();
        packets_.pop_front();
        OH_AudioCodec_PushInputBuffer(audioDec_, slot.index);
    }
}

void AudioEngine::OnCodecError(OH_AVCodec * /*codec*/, int32_t errorCode, void * /*userData*/) {
    OH_LOG_WARN(LOG_APP, "AudioCodec error: %{public}d", errorCode);
}

void AudioEngine::OnCodecStreamChanged(OH_AVCodec * /*codec*/, OH_AVFormat * /*format*/, void * /*userData*/) {}

void AudioEngine::OnCodecNeedInput(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData) {
    auto *self = static_cast<AudioEngine *>(userData);
    if (self == nullptr || buffer == nullptr || self->destroyed_.load()) {
        return;
    }
    std::lock_guard<std::mutex> lock(self->mutex_);
    if (self->audioDec_ != codec) {
        return;
    }
    self->freeInputs_.push_back({index, buffer});
    self->FeedCodecLocked();
}

void AudioEngine::OnCodecNewOutput(OH_AVCodec *codec, uint32_t index, OH_AVBuffer *buffer, void *userData) {
    auto *self = static_cast<AudioEngine *>(userData);
    if (self == nullptr || buffer == nullptr || self->destroyed_.load()) {
        return;
    }
    OH_AVCodecBufferAttr attr{};
    if (OH_AVBuffer_GetBufferAttr(buffer, &attr) == AV_ERR_OK && attr.size > 0) {
        uint8_t *src = OH_AVBuffer_GetAddr(buffer);
        if (src != nullptr) {
            std::lock_guard<std::mutex> lock(self->pcmMutex_);
            const uint8_t *p = src + attr.offset;
            self->pcmRing_.insert(self->pcmRing_.end(), p, p + attr.size);
            while (self->pcmRing_.size() > MAX_PCM_RING_BYTES) {
                self->pcmRing_.pop_front();
            }
        }
    }
    OH_AudioCodec_FreeOutputBuffer(codec, index);
}

OH_AudioData_Callback_Result AudioEngine::OnWriteAudio(
    OH_AudioRenderer * /*renderer*/, void *userData, void *audioData, int32_t audioDataSize) {
    auto *self = static_cast<AudioEngine *>(userData);
    if (self == nullptr || audioData == nullptr || audioDataSize <= 0) {
        return AUDIO_DATA_CALLBACK_RESULT_INVALID;
    }
    auto *dst = static_cast<uint8_t *>(audioData);
    std::lock_guard<std::mutex> lock(self->pcmMutex_);
    size_t avail = std::min(self->pcmRing_.size(), static_cast<size_t>(audioDataSize));
    if (avail > 0) {
        std::copy_n(self->pcmRing_.begin(), avail, dst);
        self->pcmRing_.erase(self->pcmRing_.begin(), self->pcmRing_.begin() + avail);
    }
    if (avail < static_cast<size_t>(audioDataSize)) {
        std::memset(dst + avail, 0, static_cast<size_t>(audioDataSize) - avail);
    }
    return AUDIO_DATA_CALLBACK_RESULT_VALID;
}

} // namespace airhand
