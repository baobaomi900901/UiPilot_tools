#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

typedef bool (*LocalCancelled)(const void *);
typedef size_t (*LocalData)(const void *, const uint8_t *, size_t, uint8_t *, size_t);
typedef bool (*LocalAdmit)(const void *, pid_t);
size_t uipilot_local_worker_run(const char *executable, const uint8_t *request, size_t length,
                               uint8_t *output, size_t capacity, LocalCancelled cancelled,
                               LocalData data, LocalAdmit admit, const void *owner);
