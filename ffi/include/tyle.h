#ifndef TYLE_H
#define TYLE_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct Tyle Tyle;
enum { TYLE_OK, TYLE_COMPILE_ERROR, TYLE_TRAP, TYLE_INVALID, TYLE_PANIC };
enum {
    TYLE_VOID, TYLE_BOOL, TYLE_I64, TYLE_F64, TYLE_STR, TYLE_BYTES, TYLE_TYPE,
    TYLE_I8, TYLE_I16, TYLE_I32, TYLE_U8, TYLE_U16, TYLE_U32, TYLE_U64, TYLE_F32
};
/* bits is the raw low-width integer or IEEE float bit pattern, 0/1 for
   bool, or a builtin tag for type. Only str and bytes use data/len. */
typedef struct {
    uint32_t tag;
    uint64_t bits;
    const uint8_t *data;
    size_t len;
} TyleValue;
typedef struct {
    size_t start, end;
    char message[256];
} TyleError;

/* Zero-initialize all TyleValue fields before setting inputs.
   All buffers are length-delimited. NULL is valid for zero length.
   Error output is optional. Supply exclusive, non-overlapping outputs.
   On success own *out until exactly one tyle_free. Use one thread at a time. */
int32_t tyle_compile(const char *source, size_t len, size_t depth,
                     size_t heap_bytes, Tyle **out, TyleError *error);
void tyle_free(Tyle *vm);

/* Args are borrowed only during the callback. Return zero and initialize
   the result on success. Keep host-owned result buffers alive until
   the end of tyle_call. Returning an input value verbatim is also valid.
   Never reenter this handle, throw or longjmp. */
typedef int32_t (*TyleCallback)(uint64_t user, const TyleValue *args,
                                size_t count, TyleValue *result);
int32_t tyle_grant(Tyle *vm, const char *name, size_t len,
                   const uint32_t *params, size_t count, uint32_t result,
                   uint64_t cost, TyleCallback callback, uint64_t user,
                   TyleError *error);
/* Only pub fn entry points are callable. Result buffers belong to the
   handle until the next call or free.
   Copy before using them as input to another call on this handle.
   After TYLE_PANIC only tyle_free is allowed. */
int32_t tyle_call(Tyle *vm, const char *name, size_t len,
                  const TyleValue *args, size_t count, uint64_t fuel,
                  TyleValue *out, TyleError *error);
#ifdef __cplusplus
}
#endif
#endif
