#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>

#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>

#include <hilog/log.h>
#include <napi/native_api.h>

#include "airhand.h"
#include "session_worker.h"

#undef LOG_DOMAIN
#undef LOG_TAG
#define LOG_DOMAIN 0x0420
#define LOG_TAG "AirhandNapi"

namespace {

void RustLogCallback(int32_t level, const char *msg) {
    if (msg == nullptr) {
        return;
    }
    LogLevel lv = LOG_INFO;
    switch (level) {
        case 1:
            lv = LOG_ERROR;
            break;
        case 2:
            lv = LOG_WARN;
            break;
        case 4:
        case 5:
            lv = LOG_DEBUG;
            break;
        default:
            lv = LOG_INFO;
            break;
    }
    OH_LOG_Print(LOG_APP, lv, LOG_DOMAIN, "AirhandRust", "%{public}s", msg);
}

std::string ReadStringArg(napi_env env, napi_value val) {
    napi_valuetype t = napi_undefined;
    if (napi_typeof(env, val, &t) != napi_ok || t != napi_string) {
        return "";
    }
    size_t len = 0;
    if (napi_get_value_string_utf8(env, val, nullptr, 0, &len) != napi_ok) {
        return "";
    }
    std::string out(len, '\0');
    size_t copied = 0;
    napi_get_value_string_utf8(env, val, out.data(), len + 1, &copied);
    out.resize(copied);
    return out;
}

napi_value MakeString(napi_env env, const std::string &s) {
    napi_value out = nullptr;
    napi_create_string_utf8(env, s.data(), s.size(), &out);
    return out;
}

napi_value MakeNull(napi_env env) {
    napi_value out = nullptr;
    napi_get_null(env, &out);
    return out;
}

struct EventLoopCtx {
    int64_t handle = 0;
    std::atomic<bool> running{true};
    napi_threadsafe_function tsfn = nullptr;
    std::thread thread;
};

struct SessionRegistry {
    std::mutex mutex;
    std::unordered_map<int64_t, std::unique_ptr<EventLoopCtx>> eventLoops;
    std::unordered_map<uint64_t, std::unique_ptr<airhand::SessionWorker>> sessions;
    std::unordered_map<uint64_t, napi_threadsafe_function> sessionEventTfs;
    std::unordered_map<uint64_t, napi_threadsafe_function> sessionCursorTfs;
};

SessionRegistry &Registry() {
    static SessionRegistry reg;
    return reg;
}

uint64_t SessionKey(int64_t handle, uint32_t sid) {
    return (static_cast<uint64_t>(static_cast<uint32_t>(handle)) << 32) | sid;
}

void CallStringTsfn(napi_env env, napi_value jsCb, void * /*ctx*/, void *data) {
    auto *payload = static_cast<std::string *>(data);
    if (env != nullptr && jsCb != nullptr && payload != nullptr) {
        napi_value arg = MakeString(env, *payload);
        napi_value undefined = nullptr;
        napi_get_undefined(env, &undefined);
        napi_call_function(env, undefined, jsCb, 1, &arg, nullptr);
    }
    delete payload;
}

void CallCursorTsfn(napi_env env, napi_value jsCb, void * /*ctx*/, void *data) {
    auto *upd = static_cast<airhand::CursorUpdate *>(data);
    if (env != nullptr && jsCb != nullptr && upd != nullptr) {
        char meta[256];
        std::snprintf(
            meta,
            sizeof(meta),
            "{\"visible\":%s,\"hasShape\":%s,\"cached\":%s,\"inFrame\":%s,\"slot\":%d,\"width\":%d,\"height\":%d,\"hotX\":%d,\"hotY\":%d}",
            upd->visible ? "true" : "false",
            upd->hasShape ? "true" : "false",
            upd->cached ? "true" : "false",
            upd->inFrame ? "true" : "false",
            upd->slot,
            upd->width,
            upd->height,
            upd->hotX,
            upd->hotY);
        napi_value args[2];
        args[0] = MakeString(env, meta);
        if (!upd->rgba.empty()) {
            void *abData = nullptr;
            napi_create_arraybuffer(env, upd->rgba.size(), &abData, &args[1]);
            if (abData != nullptr) {
                std::memcpy(abData, upd->rgba.data(), upd->rgba.size());
            }
        } else {
            args[1] = MakeNull(env);
        }
        napi_value undefined = nullptr;
        napi_get_undefined(env, &undefined);
        napi_call_function(env, undefined, jsCb, 2, args, nullptr);
    }
    delete upd;
}

// ───────────────────────────── NAPI 接口实现 ─────────────────────────────

napi_value Init(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    std::string filter = argc >= 1 ? ReadStringArg(env, argv[0]) : "info";
    if (filter.empty()) {
        filter = "info";
    }
    ah_init(filter.c_str(), RustLogCallback);
    napi_value ver = nullptr;
    napi_create_int32(env, ah_protocol_version(), &ver);
    return ver;
}

napi_value CheckFingerprint(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 1) {
        return MakeString(env, "missing fingerprint");
    }
    std::string fp = ReadStringArg(env, argv[0]);
    char *err = ah_check_fingerprint(fp.c_str());
    if (err == nullptr) {
        return MakeNull(env);
    }
    napi_value out = MakeString(env, err);
    ah_string_free(err);
    return out;
}

napi_value CtlStart(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 1) {
        napi_throw_error(env, nullptr, "missing LinkSettings json");
        return nullptr;
    }
    std::string cfg = ReadStringArg(env, argv[0]);
    char *err = nullptr;
    int64_t handle = ah_ctl_start(cfg.c_str(), &err);
    if (handle == 0) {
        std::string msg = err != nullptr ? err : "failed to start ctl";
        if (err != nullptr) {
            ah_string_free(err);
        }
        napi_throw_error(env, nullptr, msg.c_str());
        return nullptr;
    }
    napi_value out = nullptr;
    napi_create_int64(env, handle, &out);
    return out;
}

void StopSessionsForHandleLocked(SessionRegistry &reg, int64_t handle) {
    uint32_t prefix = static_cast<uint32_t>(handle);
    for (auto it = reg.sessions.begin(); it != reg.sessions.end();) {
        if (static_cast<uint32_t>(it->first >> 32) == prefix) {
            uint64_t k = it->first;
            it->second->Stop();
            it = reg.sessions.erase(it);
            if (auto evIt = reg.sessionEventTfs.find(k); evIt != reg.sessionEventTfs.end()) {
                napi_release_threadsafe_function(evIt->second, napi_tsfn_release);
                reg.sessionEventTfs.erase(evIt);
            }
            if (auto curIt = reg.sessionCursorTfs.find(k); curIt != reg.sessionCursorTfs.end()) {
                napi_release_threadsafe_function(curIt->second, napi_tsfn_release);
                reg.sessionCursorTfs.erase(curIt);
            }
        } else {
            ++it;
        }
    }
}

napi_value CtlStop(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    int64_t handle = 0;
    if (argc >= 1) {
        napi_get_value_int64(env, argv[0], &handle);
    }
    if (handle != 0) {
        std::unique_ptr<EventLoopCtx> evCtx;
        {
            auto &reg = Registry();
            std::lock_guard<std::mutex> lock(reg.mutex);
            StopSessionsForHandleLocked(reg, handle);
            if (auto it = reg.eventLoops.find(handle); it != reg.eventLoops.end()) {
                it->second->running.store(false);
                evCtx = std::move(it->second);
                reg.eventLoops.erase(it);
            }
        }
        if (evCtx) {
            if (evCtx->thread.joinable()) {
                evCtx->thread.join();
            }
            if (evCtx->tsfn != nullptr) {
                napi_release_threadsafe_function(evCtx->tsfn, napi_tsfn_release);
            }
        }
        ah_ctl_stop(handle);
    }
    return MakeNull(env);
}

napi_value CtlCall(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value argv[2];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 2) {
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"bad args\"}}");
    }
    int64_t handle = 0;
    napi_get_value_int64(env, argv[0], &handle);
    std::string json = ReadStringArg(env, argv[1]);
    char *res = ah_ctl_call(handle, json.c_str());
    if (res == nullptr) {
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"null result\"}}");
    }
    napi_value out = MakeString(env, res);
    ah_string_free(res);
    return out;
}

struct AsyncCallWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    int64_t handle = 0;
    std::string cmdJson;
    std::string resultJson;
};

napi_value CtlCallAsync(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value argv[2];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    auto *ctx = new AsyncCallWork();
    if (argc >= 1) {
        napi_get_value_int64(env, argv[0], &ctx->handle);
    }
    if (argc >= 2) {
        ctx->cmdJson = ReadStringArg(env, argv[1]);
    }
    napi_value promise = nullptr;
    napi_create_promise(env, &ctx->deferred, &promise);
    napi_value resource = MakeString(env, "airhand_ctl_call");
    napi_create_async_work(
        env,
        nullptr,
        resource,
        [](napi_env /*env*/, void *data) {
            auto *c = static_cast<AsyncCallWork *>(data);
            char *res = ah_ctl_call(c->handle, c->cmdJson.c_str());
            if (res != nullptr) {
                c->resultJson = res;
                ah_string_free(res);
            } else {
                c->resultJson = "{\"err\":{\"kind\":\"failed\",\"detail\":\"null result\"}}";
            }
        },
        [](napi_env env, napi_status status, void *data) {
            auto *c = static_cast<AsyncCallWork *>(data);
            if (status == napi_ok) {
                napi_resolve_deferred(env, c->deferred, MakeString(env, c->resultJson));
            } else {
                napi_reject_deferred(env, c->deferred, MakeString(env, "async work cancelled"));
            }
            napi_delete_async_work(env, c->work);
            delete c;
        },
        ctx,
        &ctx->work);
    napi_queue_async_work(env, ctx->work);
    return promise;
}

napi_value CtlStartEventLoop(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value argv[2];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 2) {
        return MakeNull(env);
    }
    int64_t handle = 0;
    napi_get_value_int64(env, argv[0], &handle);

    napi_threadsafe_function tsfn = nullptr;
    napi_value resName = MakeString(env, "airhand_events");
    if (napi_create_threadsafe_function(
            env, argv[1], nullptr, resName, 0, 1, nullptr, nullptr, nullptr, CallStringTsfn, &tsfn) != napi_ok) {
        return MakeNull(env);
    }

    auto ctx = std::make_unique<EventLoopCtx>();
    ctx->handle = handle;
    ctx->tsfn = tsfn;
    EventLoopCtx *raw = ctx.get();

    std::unique_ptr<EventLoopCtx> prev;
    {
        auto &reg = Registry();
        std::lock_guard<std::mutex> lock(reg.mutex);
        if (auto it = reg.eventLoops.find(handle); it != reg.eventLoops.end()) {
            it->second->running.store(false);
            prev = std::move(it->second);
            reg.eventLoops.erase(it);
        }
        reg.eventLoops.emplace(handle, std::move(ctx));
    }
    if (prev) {
        if (prev->thread.joinable()) {
            prev->thread.join();
        }
        if (prev->tsfn != nullptr) {
            napi_release_threadsafe_function(prev->tsfn, napi_tsfn_release);
        }
    }

    raw->thread = std::thread([raw]() {
        while (raw->running.load()) {
            char *ev = ah_ctl_poll_event(raw->handle, 120);
            if (ev == nullptr) {
                continue;
            }
            auto *msg = new std::string(ev);
            ah_string_free(ev);
            if (napi_call_threadsafe_function(raw->tsfn, msg, napi_tsfn_blocking) != napi_ok) {
                delete msg;
                break;
            }
        }
    });
    return MakeNull(env);
}

napi_value CtlStartSessionLoop(napi_env env, napi_callback_info info) {
    size_t argc = 5;
    napi_value argv[5];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 5) {
        napi_throw_error(env, nullptr, "ctlStartSessionLoop requires 5 args");
        return nullptr;
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    bool audioEnabled = false;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    napi_get_value_bool(env, argv[2], &audioEnabled);

    napi_threadsafe_function evTsfn = nullptr;
    napi_threadsafe_function curTsfn = nullptr;
    napi_create_threadsafe_function(
        env, argv[3], nullptr, MakeString(env, "airhand_sess_ev"), 0, 1, nullptr, nullptr, nullptr, CallStringTsfn, &evTsfn);
    napi_create_threadsafe_function(
        env, argv[4], nullptr, MakeString(env, "airhand_sess_cur"), 0, 1, nullptr, nullptr, nullptr, CallCursorTsfn, &curTsfn);

    uint64_t key = SessionKey(handle, sid);
    std::unique_ptr<airhand::SessionWorker> oldWorker;
    napi_threadsafe_function oldEv = nullptr;
    napi_threadsafe_function oldCur = nullptr;

    auto worker = std::make_unique<airhand::SessionWorker>(
        handle,
        sid,
        audioEnabled,
        [evTsfn](std::string json) {
            auto *p = new std::string(std::move(json));
            if (napi_call_threadsafe_function(evTsfn, p, napi_tsfn_nonblocking) != napi_ok) {
                delete p;
            }
        },
        [curTsfn](airhand::CursorUpdate upd) {
            auto *p = new airhand::CursorUpdate(std::move(upd));
            if (napi_call_threadsafe_function(curTsfn, p, napi_tsfn_nonblocking) != napi_ok) {
                delete p;
            }
        });

    {
        auto &reg = Registry();
        std::lock_guard<std::mutex> lock(reg.mutex);
        if (auto it = reg.sessions.find(key); it != reg.sessions.end()) {
            oldWorker = std::move(it->second);
            reg.sessions.erase(it);
        }
        if (auto it = reg.sessionEventTfs.find(key); it != reg.sessionEventTfs.end()) {
            oldEv = it->second;
            reg.sessionEventTfs.erase(it);
        }
        if (auto it = reg.sessionCursorTfs.find(key); it != reg.sessionCursorTfs.end()) {
            oldCur = it->second;
            reg.sessionCursorTfs.erase(it);
        }
        reg.sessions.emplace(key, std::move(worker));
        reg.sessionEventTfs.emplace(key, evTsfn);
        reg.sessionCursorTfs.emplace(key, curTsfn);
    }

    if (oldWorker) {
        oldWorker->Stop();
    }
    if (oldEv != nullptr) {
        napi_release_threadsafe_function(oldEv, napi_tsfn_release);
    }
    if (oldCur != nullptr) {
        napi_release_threadsafe_function(oldCur, napi_tsfn_release);
    }
    return MakeNull(env);
}

napi_value CtlStopSessionLoop(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value argv[2];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 2) {
        return MakeNull(env);
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    uint64_t key = SessionKey(handle, sid);

    std::unique_ptr<airhand::SessionWorker> worker;
    napi_threadsafe_function evTsfn = nullptr;
    napi_threadsafe_function curTsfn = nullptr;
    {
        auto &reg = Registry();
        std::lock_guard<std::mutex> lock(reg.mutex);
        if (auto it = reg.sessions.find(key); it != reg.sessions.end()) {
            worker = std::move(it->second);
            reg.sessions.erase(it);
        }
        if (auto it = reg.sessionEventTfs.find(key); it != reg.sessionEventTfs.end()) {
            evTsfn = it->second;
            reg.sessionEventTfs.erase(it);
        }
        if (auto it = reg.sessionCursorTfs.find(key); it != reg.sessionCursorTfs.end()) {
            curTsfn = it->second;
            reg.sessionCursorTfs.erase(it);
        }
    }
    if (worker) {
        worker->Stop();
    }
    if (evTsfn != nullptr) {
        napi_release_threadsafe_function(evTsfn, napi_tsfn_release);
    }
    if (curTsfn != nullptr) {
        napi_release_threadsafe_function(curTsfn, napi_tsfn_release);
    }
    return MakeNull(env);
}

napi_value CtlAttachSurface(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value argv[3];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 3) {
        return MakeNull(env);
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    std::string sidStr = ReadStringArg(env, argv[2]);
    if (sidStr.empty()) {
        return MakeNull(env);
    }
    uint64_t surfaceId = std::strtoull(sidStr.c_str(), nullptr, 10);
    auto &reg = Registry();
    std::lock_guard<std::mutex> lock(reg.mutex);
    if (auto it = reg.sessions.find(SessionKey(handle, sid)); it != reg.sessions.end()) {
        it->second->AttachSurface(surfaceId);
    }
    return MakeNull(env);
}

napi_value CtlDetachSurface(napi_env env, napi_callback_info info) {
    size_t argc = 2;
    napi_value argv[2];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 2) {
        return MakeNull(env);
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    auto &reg = Registry();
    std::lock_guard<std::mutex> lock(reg.mutex);
    if (auto it = reg.sessions.find(SessionKey(handle, sid)); it != reg.sessions.end()) {
        it->second->DetachSurface();
    }
    return MakeNull(env);
}

napi_value CtlSetAudioEnabled(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value argv[3];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 3) {
        return MakeNull(env);
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    bool on = false;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    napi_get_value_bool(env, argv[2], &on);
    auto &reg = Registry();
    std::lock_guard<std::mutex> lock(reg.mutex);
    if (auto it = reg.sessions.find(SessionKey(handle, sid)); it != reg.sessions.end()) {
        it->second->SetAudioEnabled(on);
    }
    return MakeNull(env);
}

struct FilesListWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    int64_t key = 0;
    std::string pathJson;
    bool recursive = false;
    std::string resultJson;
};

napi_value FilesListAsync(napi_env env, napi_callback_info info) {
    size_t argc = 3;
    napi_value argv[3];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    auto *ctx = new FilesListWork();
    if (argc >= 1) napi_get_value_int64(env, argv[0], &ctx->key);
    if (argc >= 2) ctx->pathJson = ReadStringArg(env, argv[1]);
    if (argc >= 3) napi_get_value_bool(env, argv[2], &ctx->recursive);

    napi_value promise = nullptr;
    napi_create_promise(env, &ctx->deferred, &promise);
    napi_create_async_work(
        env,
        nullptr,
        MakeString(env, "airhand_files_list"),
        [](napi_env /*env*/, void *data) {
            auto *c = static_cast<FilesListWork *>(data);
            char *res = ah_files_list(c->key, c->pathJson.c_str(), c->recursive);
            if (res != nullptr) {
                c->resultJson = res;
                ah_string_free(res);
            } else {
                c->resultJson = "{\"error\":\"io\"}";
            }
        },
        [](napi_env env, napi_status status, void *data) {
            auto *c = static_cast<FilesListWork *>(data);
            if (status == napi_ok) {
                napi_resolve_deferred(env, c->deferred, MakeString(env, c->resultJson));
            } else {
                napi_reject_deferred(env, c->deferred, MakeString(env, "cancelled"));
            }
            napi_delete_async_work(env, c->work);
            delete c;
        },
        ctx,
        &ctx->work);
    napi_queue_async_work(env, ctx->work);
    return promise;
}

struct FileDownloadWork {
    napi_async_work work = nullptr;
    napi_deferred deferred = nullptr;
    int64_t key = 0;
    std::string pathJson;
    int64_t size = 0;
    int64_t mtime = -1;
    std::string destPath;
    std::string resultJson;
};

napi_value FilesDownloadAsync(napi_env env, napi_callback_info info) {
    size_t argc = 5;
    napi_value argv[5];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    auto *ctx = new FileDownloadWork();
    if (argc >= 1) napi_get_value_int64(env, argv[0], &ctx->key);
    if (argc >= 2) ctx->pathJson = ReadStringArg(env, argv[1]);
    if (argc >= 3) napi_get_value_int64(env, argv[2], &ctx->size);
    if (argc >= 4) napi_get_value_int64(env, argv[3], &ctx->mtime);
    if (argc >= 5) ctx->destPath = ReadStringArg(env, argv[4]);

    napi_value promise = nullptr;
    napi_create_promise(env, &ctx->deferred, &promise);
    napi_create_async_work(
        env,
        nullptr,
        MakeString(env, "airhand_files_download"),
        [](napi_env /*env*/, void *data) {
            auto *c = static_cast<FileDownloadWork *>(data);
            int64_t fd = ah_files_open(c->key, c->pathJson.c_str(), c->size, c->mtime);
            if (fd == 0) {
                c->resultJson = "{\"ok\":false,\"error\":\"expired\"}";
                return;
            }
            std::ofstream out(c->destPath, std::ios::binary | std::ios::trunc);
            if (!out.is_open()) {
                ah_files_close(fd);
                c->resultJson = "{\"ok\":false,\"error\":\"cannot open destination file\"}";
                return;
            }
            std::vector<uint8_t> buf(64 * 1024);
            int64_t offset = 0;
            bool failed = false;
            while (true) {
                int64_t n = ah_files_read(fd, offset, buf.data(), buf.size());
                if (n < 0) {
                    failed = true;
                    break;
                }
                if (n == 0) {
                    break;
                }
                out.write(reinterpret_cast<const char *>(buf.data()), n);
                if (!out.good()) {
                    failed = true;
                    break;
                }
                offset += n;
            }
            out.close();
            ah_files_close(fd);
            char msg[160];
            if (failed) {
                std::snprintf(msg, sizeof(msg), "{\"ok\":false,\"error\":\"read/write interrupted at %lld\"}",
                              static_cast<long long>(offset));
            } else {
                std::snprintf(msg, sizeof(msg), "{\"ok\":true,\"bytes\":%lld}", static_cast<long long>(offset));
            }
            c->resultJson = msg;
        },
        [](napi_env env, napi_status status, void *data) {
            auto *c = static_cast<FileDownloadWork *>(data);
            if (status == napi_ok) {
                napi_resolve_deferred(env, c->deferred, MakeString(env, c->resultJson));
            } else {
                napi_reject_deferred(env, c->deferred, MakeString(env, "cancelled"));
            }
            napi_delete_async_work(env, c->work);
            delete c;
        },
        ctx,
        &ctx->work);
    napi_queue_async_work(env, ctx->work);
    return promise;
}

napi_value CtlOfferLocalFile(napi_env env, napi_callback_info info) {
    size_t argc = 4;
    napi_value argv[4];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    if (argc < 4) {
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"bad args\"}}");
    }
    int64_t handle = 0;
    uint32_t sid = 0;
    napi_get_value_int64(env, argv[0], &handle);
    napi_get_value_uint32(env, argv[1], &sid);
    std::string fileName = ReadStringArg(env, argv[2]);
    std::string localPath = ReadStringArg(env, argv[3]);

    int fd = ::open(localPath.c_str(), O_RDONLY);
    if (fd < 0) {
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"cannot open file\"}}");
    }
    struct stat st{};
    if (::fstat(fd, &st) != 0) {
        ::close(fd);
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"fstat failed\"}}");
    }

    std::string escapedName;
    escapedName.reserve(fileName.size());
    for (char c : fileName) {
        if (c == '"' || c == '\\') {
            escapedName.push_back('\\');
        }
        escapedName.push_back(c);
    }

    char prefix[128];
    std::snprintf(prefix, sizeof(prefix), "{\"cmd\":\"offerFiles\",\"sid\":%u,\"files\":[{\"name\":\"", sid);
    char suffix[128];
    std::snprintf(suffix, sizeof(suffix), "\",\"size\":%lld,\"fd\":%d}]}", static_cast<long long>(st.st_size), fd);
    std::string cmd = std::string(prefix) + escapedName + suffix;

    char *res = ah_ctl_call(handle, cmd.c_str());
    if (res == nullptr) {
        return MakeString(env, "{\"err\":{\"kind\":\"failed\",\"detail\":\"null result\"}}");
    }
    napi_value out = MakeString(env, res);
    ah_string_free(res);
    return out;
}

napi_value FilesReady(napi_env env, napi_callback_info info) {
    size_t argc = 1;
    napi_value argv[1];
    napi_get_cb_info(env, info, &argc, argv, nullptr, nullptr);
    int64_t key = 0;
    if (argc >= 1) {
        napi_get_value_int64(env, argv[0], &key);
        ah_files_ready(key);
    }
    return MakeNull(env);
}

napi_value Export(napi_env env, napi_value exports) {
    napi_property_descriptor desc[] = {
        {"init", nullptr, Init, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"checkFingerprint", nullptr, CheckFingerprint, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlStart", nullptr, CtlStart, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlStop", nullptr, CtlStop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlCall", nullptr, CtlCall, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlCallAsync", nullptr, CtlCallAsync, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlStartEventLoop", nullptr, CtlStartEventLoop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlStartSessionLoop", nullptr, CtlStartSessionLoop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlStopSessionLoop", nullptr, CtlStopSessionLoop, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlAttachSurface", nullptr, CtlAttachSurface, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlDetachSurface", nullptr, CtlDetachSurface, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlSetAudioEnabled", nullptr, CtlSetAudioEnabled, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"filesListAsync", nullptr, FilesListAsync, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"filesDownloadAsync", nullptr, FilesDownloadAsync, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"filesReady", nullptr, FilesReady, nullptr, nullptr, nullptr, napi_default, nullptr},
        {"ctlOfferLocalFile", nullptr, CtlOfferLocalFile, nullptr, nullptr, nullptr, napi_default, nullptr},
    };
    napi_define_properties(env, exports, sizeof(desc) / sizeof(desc[0]), desc);
    return exports;
}

} // namespace

static napi_module g_airhandModule = {
    .nm_version = 1,
    .nm_flags = 0,
    .nm_filename = nullptr,
    .nm_register_func = Export,
    .nm_modname = "airhand_bridge",
    .nm_priv = nullptr,
    .reserved = {nullptr},
};

extern "C" __attribute__((constructor)) void RegisterAirhandBridgeModule(void) {
    napi_module_register(&g_airhandModule);
}
