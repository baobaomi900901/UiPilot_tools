#pragma once
#include <cstdint>
#include <cerrno>
#include <unistd.h>

// Local arm64-only anonymous pipe. No variable-sized allocation or stride negotiation.
namespace OSR {
constexpr uint32_t width = 480, height = 320, bytes = width * height * 4;
constexpr uint32_t magic = 0x3152534f;
enum Kind : uint32_t { pixels = 1, retire = 2 };
struct Header {
  uint64_t owner;
  uint32_t magic, kind, epoch, sequence, width, height, length, reserved;
};
static_assert(sizeof(Header) == 40);
inline bool transfer(int fd, void* dest, size_t size, bool send) {
  auto p = static_cast<unsigned char*>(dest);
  while (size) {
    ssize_t n = send ? write(fd, p, size) : read(fd, p, size);
    if (n < 0 && errno == EINTR) continue;
    if (n <= 0) return false;
    p += n;
    size -= n;
  }
  return true;
}
}
