#pragma once

#include <atomic>
#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <thread>
#include <vector>

#include "audio_engine.h"
#include "video_decoder.h"

namespace airhand {

struct CursorUpdate {
    bool visible = true;
    bool hasShape = false;
    bool cached = false;
    bool inFrame = false;
    int slot = 0;
    int width = 0;
    int height = 0;
    int hotX = 0;
    int hotY = 0;
    std::vector<uint8_t> rgba;
};

class SessionWorker {
public:
    using EventCallback = std::function<void(std::string json)>;
    using CursorCallback = std::function<void(CursorUpdate update)>;

    SessionWorker(
        int64_t handle,
        uint32_t sid,
        bool audioEnabled,
        EventCallback onEvent,
        CursorCallback onCursor);
    ~SessionWorker();

    SessionWorker(const SessionWorker &) = delete;
    SessionWorker &operator=(const SessionWorker &) = delete;

    void AttachSurface(uint64_t surfaceId);
    void DetachSurface();
    void SetAudioEnabled(bool enabled);
    void ResetMedia();
    void Stop();

private:
    void Run();
    void HandlePacket(const uint8_t *data, size_t len);
    void EmitStatsEvent(int codec, int width, int height, const std::string &mime);
    void EmitNoticeError(const std::string &msg);
    void SendKeyframe();

    int64_t handle_;
    uint32_t sid_;
    EventCallback onEvent_;
    CursorCallback onCursor_;

    std::unique_ptr<VideoDecoder> video_;
    std::unique_ptr<AudioEngine> audio_;

    std::atomic<bool> running_{true};
    std::thread thread_;
};

} // namespace airhand
