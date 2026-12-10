#include "session_worker.h"

#include <cstdio>
#include <cstring>

#include <hilog/log.h>

#include "airhand.h"

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x0420
#define LOG_TAG "AirhandSession"

namespace airhand {

namespace {
uint16_t ReadU16LE(const uint8_t *p) {
    return static_cast<uint16_t>(p[0]) | (static_cast<uint16_t>(p[1]) << 8);
}

uint32_t ReadU32LE(const uint8_t *p) {
    return static_cast<uint32_t>(p[0]) |
           (static_cast<uint32_t>(p[1]) << 8) |
           (static_cast<uint32_t>(p[2]) << 16) |
           (static_cast<uint32_t>(p[3]) << 24);
}

int64_t ReadI64LE(const uint8_t *p) {
    uint64_t v = 0;
    for (int i = 0; i < 8; ++i) {
        v |= static_cast<uint64_t>(p[i]) << (i * 8);
    }
    return static_cast<int64_t>(v);
}

constexpr size_t MEDIA_HEADER_MIN = 24;
constexpr uint8_t MEDIA_VIDEO = 1;
constexpr uint8_t MEDIA_CURSOR = 2;
constexpr uint8_t MEDIA_AUDIO = 3;
} // namespace

SessionWorker::SessionWorker(
    int64_t handle,
    uint32_t sid,
    bool audioEnabled,
    EventCallback onEvent,
    CursorCallback onCursor)
    : handle_(handle),
      sid_(sid),
      onEvent_(std::move(onEvent)),
      onCursor_(std::move(onCursor)) {
    video_ = std::make_unique<VideoDecoder>(
        [this]() { SendKeyframe(); },
        [this](int codec, int w, int h, const std::string &mime) {
            EmitStatsEvent(codec, w, h, mime);
        },
        [this](const std::string &msg) { EmitNoticeError(msg); });
    audio_ = std::make_unique<AudioEngine>();
    audio_->SetEnabled(audioEnabled);
    thread_ = std::thread([this]() { Run(); });
}

SessionWorker::~SessionWorker() {
    Stop();
}

void SessionWorker::Stop() {
    bool expected = true;
    if (running_.compare_exchange_strong(expected, false)) {
        if (thread_.joinable()) {
            thread_.join();
        }
    }
    if (audio_) {
        audio_->SetEnabled(false);
    }
    if (video_) {
        video_->DetachSurface();
    }
}

void SessionWorker::AttachSurface(uint64_t surfaceId) {
    if (video_) {
        video_->AttachSurface(surfaceId);
    }
}

void SessionWorker::DetachSurface() {
    if (video_) {
        video_->DetachSurface();
    }
}

void SessionWorker::SetAudioEnabled(bool enabled) {
    if (audio_) {
        audio_->SetEnabled(enabled);
    }
}

void SessionWorker::ResetMedia() {
    if (video_) {
        video_->ResetStream();
    }
    if (audio_) {
        audio_->Reset();
    }
}

void SessionWorker::SendKeyframe() {
    char cmd[64];
    std::snprintf(cmd, sizeof(cmd), "{\"cmd\":\"keyframe\",\"sid\":%u}", sid_);
    char *res = ah_ctl_call(handle_, cmd);
    if (res != nullptr) {
        ah_string_free(res);
    }
}

void SessionWorker::EmitStatsEvent(int codec, int width, int height, const std::string &mime) {
    if (!onEvent_) {
        return;
    }
    char json[256];
    std::snprintf(
        json,
        sizeof(json),
        "{\"type\":\"ohosDecoder\",\"codec\":%d,\"width\":%d,\"height\":%d,\"mime\":\"%s\"}",
        codec,
        width,
        height,
        mime.c_str());
    onEvent_(json);
}

void SessionWorker::EmitNoticeError(const std::string &msg) {
    if (!onEvent_) {
        return;
    }
    std::string escaped;
    escaped.reserve(msg.size());
    for (char c : msg) {
        if (c == '"' || c == '\\') {
            escaped.push_back('\\');
        }
        if (c == '\n' || c == '\r') {
            escaped.push_back(' ');
        } else {
            escaped.push_back(c);
        }
    }
    onEvent_("{\"type\":\"ohosError\",\"detail\":\"" + escaped + "\"}");
}

void SessionWorker::Run() {
    while (running_.load()) {
        uint8_t *buf = nullptr;
        size_t len = 0;
        int32_t rc = ah_ctl_poll_session(handle_, sid_, 80, &buf, &len);
        if (rc < 0) {
            OH_LOG_INFO(LOG_APP, "Session %{public}u closed from Rust poll", sid_);
            if (onEvent_) {
                onEvent_("{\"type\":\"ohosPollEnded\"}");
            }
            break;
        }
        if (rc == 0 || buf == nullptr || len == 0) {
            continue;
        }
        HandlePacket(buf, len);
        ah_bytes_free(buf, len);
    }
}

void SessionWorker::HandlePacket(const uint8_t *data, size_t len) {
    if (data[0] == '{') {
        if (onEvent_) {
            onEvent_(std::string(reinterpret_cast<const char *>(data), len));
        }
        return;
    }
    if (len < MEDIA_HEADER_MIN) {
        return;
    }
    uint8_t headerLen = data[3];
    if (headerLen < MEDIA_HEADER_MIN || headerLen > len) {
        return;
    }
    uint8_t kind = data[0];
    size_t payloadLen = len - headerLen;
    const uint8_t *payload = data + headerLen;

    if (kind == MEDIA_VIDEO) {
        uint32_t seq = ReadU32LE(data + 4);
        int codec = static_cast<int>(data[2]);
        if (codec <= 2 && payloadLen > 0 && video_) {
            EncodedVideoFrame frame;
            frame.seq = seq;
            frame.key = (data[1] & 1) != 0;
            frame.codec = codec;
            frame.width = static_cast<int>(ReadU16LE(data + 8));
            frame.height = static_cast<int>(ReadU16LE(data + 10));
            frame.ptsUs = ReadI64LE(data + 16);
            frame.data.assign(payload, payload + payloadLen);
            video_->SubmitFrame(std::move(frame));
        }
        ah_ctl_ack(handle_, sid_, seq);
        return;
    }

    if (kind == MEDIA_CURSOR) {
        if (!onCursor_) {
            return;
        }
        uint8_t flags = data[1];
        CursorUpdate update;
        update.visible = (flags & 1) != 0;
        update.hasShape = (flags & 2) != 0;
        update.cached = (flags & 4) != 0;
        update.inFrame = (flags & 8) != 0;
        update.slot = static_cast<int>(data[2]);
        if (update.hasShape) {
            update.width = static_cast<int>(ReadU16LE(data + 8));
            update.height = static_cast<int>(ReadU16LE(data + 10));
            update.hotX = static_cast<int>(ReadU16LE(data + 12));
            update.hotY = static_cast<int>(ReadU16LE(data + 14));
            if (payloadLen > 0) {
                update.rgba.assign(payload, payload + payloadLen);
            }
        }
        onCursor_(std::move(update));
        return;
    }

    if (kind == MEDIA_AUDIO && payloadLen > 0 && audio_) {
        OpusPacket pkt;
        pkt.start = (data[1] & 1) != 0;
        pkt.ptsUs = ReadI64LE(data + 16);
        pkt.data.assign(payload, payload + payloadLen);
        audio_->SubmitOpus(std::move(pkt));
    }
}

} // namespace airhand
