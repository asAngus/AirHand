// Airhand 鸿蒙（HarmonyOS NEXT / API 18+）控制端 Rust 动态库（libairhand_ohos.so）C 接口
#ifndef AIRHAND_OHOS_H
#define AIRHAND_OHOS_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef void (*ah_log_fn)(int32_t level, const char *msg);

void ah_init(const char *filter, ah_log_fn log);
int32_t ah_protocol_version(void);
char *ah_check_fingerprint(const char *fp);
void ah_string_free(char *s);
void ah_bytes_free(uint8_t *p, size_t len);

// ── 控制端 ──
int64_t ah_ctl_start(const char *cfg, char **err);
void ah_ctl_stop(int64_t h);
char *ah_ctl_poll_event(int64_t h, int32_t timeout_ms);
char *ah_ctl_call(int64_t h, const char *json);
int32_t ah_ctl_poll_session(int64_t h, uint32_t sid, int32_t timeout_ms, uint8_t **out, size_t *len);
void ah_ctl_ack(int64_t h, uint32_t sid, uint32_t seq);
void ah_ctl_mic(int64_t h, uint32_t sid, const uint8_t *data, size_t len);

// ── 剪贴板文件传输 ──
char *ah_files_list(int64_t key, const char *path, bool recursive);
int64_t ah_files_open(int64_t key, const char *path, int64_t size, int64_t mtime);
int64_t ah_files_read(int64_t file, int64_t offset, uint8_t *buf, size_t len);
void ah_files_close(int64_t file);
void ah_files_ready(int64_t key);

#ifdef __cplusplus
}
#endif

#endif
