#pragma once
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

// Fixed private smoke frame: NUL discriminator, 24 ASCII alphanumerics,
// big-endian ephemeral TCP port. No file path, address or content field.
bool uipilot_smoke_all_denied(const uint8_t *frame, size_t length);
