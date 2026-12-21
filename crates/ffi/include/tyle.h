#ifndef TYLE_H
#define TYLE_H
#include <stdint.h>
#include <stddef.h>
#ifdef __cplusplus
extern "C" {
#endif

typedef struct Tyle Tyle;
enum { TYLE_OK, TYLE_COMPILE_ERROR, TYLE_TRAP, TYLE_INVALID, TYLE_PANIC,
       TYLE_YIELDED, TYLE_WAITING, TYLE_PAUSED };
enum {
    TYLE_VOID, TYLE_BOOL, TYLE_I64, TYLE_F64, TYLE_STR, TYLE_BYTES, TYLE_TYPE,
    TYLE_I8, TYLE_I16, TYLE_I32, TYLE_U8, TYLE_U16, TYLE_U32, TYLE_U64, TYLE_F32, TYLE_ATOM
};
/* bits is the raw low-width integer or IEEE float bit pattern, 0/1 for
   bool, or a registered tag for type. str, atom and bytes use data/len in bytes.
   Aggregate data points to an aligned array of len TyleValue children.
   bits is the zero-based variant for enums, zero for other aggregates.
   Fields follow declaration order. Maps alternate keys and values. */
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

/* Register each named data type including nested types before use.
   Tags are valid only with the originating handle. Builtins return their
   existing tags. Use concrete type names without spaces, e.g. Vec<Item>. */
int32_t tyle_type(Tyle *vm, const char *name, size_t len,
                  uint32_t *out, TyleError *error);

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

/* Cooperative driver. Only one invocation per handle, on its owner thread.
   start borrows its args and returns 0 after accepting the request. Copy
   inputs before returning. Deliver its result later from outside the callback.
   cancel notifies the host when an accepted request loses a race or is
   abandoned. Neither callback may reenter the handle or unwind. */
typedef int32_t (*TyleStart)(uint64_t user, size_t request,
                             const TyleValue *args, size_t count);
typedef void (*TyleCancel)(uint64_t user, size_t request);
int32_t tyle_grant_suspend(Tyle *vm, const char *name, size_t len,
                           const uint32_t *params, size_t count, uint32_t result,
                           uint64_t cost, TyleStart start, TyleCancel cancel,
                           uint64_t user, TyleError *error);
int32_t tyle_begin(Tyle *vm, const char *name, size_t len,
                   const TyleValue *args, size_t count, uint64_t fuel,
                   TyleError *error);
/* OK returns the final value. YIELDED returns a yielded value or void.
   PAUSED can run again, WAITING needs a completion. Never refills fuel.
   Copy any output data before the next operation on the handle. */
int32_t tyle_resume(Tyle *vm, uint64_t instructions, TyleValue *out, TyleError *error);
/* A NULL result fails the invocation with HostError. Late/duplicate IDs
   return INVALID without affecting execution. Input is copied before return. */
int32_t tyle_complete(Tyle *vm, size_t request, const TyleValue *result, TyleError *error);
int32_t tyle_cancel(Tyle *vm, TyleError *error);
#ifdef __cplusplus
}
#endif
#endif
