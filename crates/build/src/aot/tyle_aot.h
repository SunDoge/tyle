#ifndef TYLE_AOT_FFI_H
#define TYLE_AOT_FFI_H
#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>
// Borrowed views, valid for one synchronous call. No trailing NUL required.
// Returned views must stay readable until the runtime finishes copying them.
typedef struct { const uint8_t *data; size_t len; } TyleStr;
typedef struct { const uint8_t *data; size_t len; } TyleBytes;
// Collection parameters are (const T *, size_t). Returned slices use one
// typed view so that length and element type are checked together.
#define TYLE_SLICE(Name, T) typedef struct { const T *data; size_t len; } Name
TYLE_SLICE(TyleI8Slice, int8_t);
TYLE_SLICE(TyleI16Slice, int16_t);
TYLE_SLICE(TyleI32Slice, int32_t);
TYLE_SLICE(TyleI64Slice, int64_t);
TYLE_SLICE(TyleU8Slice, uint8_t);
TYLE_SLICE(TyleU16Slice, uint16_t);
TYLE_SLICE(TyleU32Slice, uint32_t);
TYLE_SLICE(TyleU64Slice, uint64_t);
TYLE_SLICE(TyleF32Slice, float);
TYLE_SLICE(TyleF64Slice, double);
TYLE_SLICE(TyleBoolSlice, bool);
TYLE_SLICE(TyleStrSlice, TyleStr);
TYLE_SLICE(TyleBytesSlice, TyleBytes);
#endif
