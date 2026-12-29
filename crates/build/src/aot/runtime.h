// Tyle native runtime. Host calls own the scheduler. No global mutable state.
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <stdio.h>
#include <stdbool.h>
#include <string.h>
#include <inttypes.h>
#include <setjmp.h>
#include <math.h>
#ifdef TY_RUST
typedef struct { uint64_t bits; const uint8_t *data; size_t len; const void *fields; uint32_t kind; } TyRaw;
typedef bool (*TyCallback)(void *, size_t, const TyRaw *, TyRaw *);
#endif
#ifdef TY_SELECT_SITES
typedef struct { uint64_t id; size_t dest, target, handle, offset; } TyCase;
typedef struct {
    size_t count, site, fallback;
    TyCase cases[32];
} TyWait;
#endif
typedef struct TyObject TyObject;
typedef struct {
    uint64_t bits;
    TyObject *obj;
} TyValue;
// Keep internal linkage for the single-file embedding API.
#ifdef TY_SPLIT
#define TY_API extern
#else
#define TY_API static
#endif
TY_API size_t ty_hash(const TyValue *);
TY_API bool ty_equal(const TyValue *, const TyValue *);
TY_API bool ty_less(const TyValue *, const TyValue *);
// STC_HEADERS
// STC 5 uses ten bits for probe distances. Bound the indexed prefix.
#define TY_INDEX_KEYS 1022
enum TyKind { TY_TEXT, TY_RECORD, TY_VEC, TY_MAP, TY_CELL, TY_CLOSURE, TY_NATIVE };
struct TyObject {
    TyObject *next, *gray;
    bool marked;
    enum TyKind kind;
    size_t size, charge;
    TyVec fields;
    // Native resources never have a map index. Keep other objects compact.
    union {
        TyMap index;
        struct { void *ptr; void (*release)(void *); } native;
    };
    unsigned char text[];
};
typedef union TyScratch TyScratch;
union TyScratch {
    struct { TyScratch *next; size_t cost; } block;
    max_align_t alignment;
};
typedef struct {
    TyScratch *scratch;
    TyObject *first;
    size_t bytes, threshold;
} TyHeap;
typedef struct TyFrame {
    struct TyFrame *caller;
    size_t fn, pc, dest, count, depth;
    TyValue r[];
} TyFrame;
#ifdef TY_DEFER
typedef struct {
    TyFrame *owner;
    size_t id, count, offset;
    TyValue args[4];
} TyDeferred;
#endif
typedef struct {
    TyHeap heap;
    TyFrame *tasks[32];
    bool yielded;
    unsigned queue[32], front, count, current;
    TyValue result;
    uint64_t fuel;
    size_t offset;
    const char *error;
    jmp_buf escape;
#ifdef TY_DEFER
    TyDeferred deferred[16];
    unsigned registered;
#endif
#ifdef TY_RUST
    void *context;
    TyCallback callback;
#ifdef TY_PROVIDER_COUNT
    TyValue providers[TY_PROVIDER_COUNT];
#endif
#ifdef TY_SELECT_SITES
    TyWait waits[32];
    unsigned char cursor[TY_SELECT_SITES];
    unsigned parked, handles;
#endif
#endif
} TyIsolate;
static TyValue ty_num(uint64_t bits) { return (TyValue){bits, NULL}; }
static TyValue ty_float(double x) {
    uint64_t b;
    memcpy(&b, &x, 8);
    return ty_num(b);
}
static TyValue ty_single(float x) {
    uint32_t b;
    memcpy(&b, &x, 4);
    return ty_num(b);
}
static double ty_f64(TyValue x) {
    double f;
    memcpy(&f, &x.bits, 8);
    return f;
}
static float ty_f32(TyValue x) {
    float f;
    uint32_t b = (uint32_t)x.bits;
    memcpy(&f, &b, 4);
    return f;
}

TY_API uint64_t ty_budget(void);
TY_API _Noreturn void ty_fail(TyIsolate *s, const char *error);
TY_API void ty_check(TyIsolate *s, bool ok);
TY_API void *ty_scratch(TyIsolate *s, size_t count, size_t width);
TY_API void ty_clear_scratch(TyHeap *h);
TY_API void ty_clear(TyHeap *h);
TY_API void ty_gc(TyIsolate *s);
TY_API TyObject *ty_alloc(TyIsolate *s, TyHeap *h, enum TyKind kind, size_t n);
TY_API TyValue ty_text(TyIsolate *s, const unsigned char *p, size_t n);
TY_API TyValue ty_concat(TyIsolate *s, TyValue x, TyValue y);
TY_API void ty_append(TyIsolate *s, TyObject *o, TyValue v);
TY_API TyValue ty_record(TyIsolate *s, enum TyKind kind, size_t tag, size_t n,
                         const TyValue *values);
TY_API TyValue ty_trim(TyIsolate *, TyObject *, bool, bool);
TY_API TyValue ty_join(TyIsolate *s, size_t n, const TyValue *parts, TyObject *sep);
TY_API unsigned ty_width(uint64_t code);
TY_API TyValue ty_utf8(TyIsolate *s, TyValue data);
TY_API TyValue ty_scalar(TyIsolate *s, TyObject *o, uint64_t at, bool reverse);
TY_API void ty_index(TyIsolate *s, TyObject *o);
TY_API size_t ty_find(TyObject *o, TyValue key);
TY_API TyValue ty_map_literal(TyIsolate *s, size_t n, const TyValue *values);
TY_API TyValue ty_update(TyIsolate *s, TyValue old, TyValue key, TyValue value);
TY_API TyValue ty_get(TyIsolate *s, TyValue a, TyValue k, int part);
TY_API TyValue ty_project(TyIsolate *s, TyValue a, unsigned part);
TY_API TyValue ty_sort(TyIsolate *s, TyValue src, unsigned mode);
TY_API TyValue ty_slice(TyIsolate *s, TyValue src, uint64_t start, uint64_t end, bool utf8,
                        bool reverse);
TY_API size_t ty_regs(size_t fn);
TY_API void ty_step(TyIsolate *s, TyFrame *f);
TY_API void ty_enqueue(TyIsolate *s, unsigned t);
TY_API void ty_enter(TyIsolate *s, unsigned task, size_t fn, size_t dest, size_t n,
                     const TyValue *args);
TY_API void ty_spawn(TyIsolate *s, size_t fn, size_t n, const TyValue *args);
#ifdef TY_DEFER
TY_API void ty_defer(TyIsolate *, TyFrame *, size_t, size_t, const TyValue *);
TY_API void ty_drain(TyIsolate *, TyFrame *, size_t);
TY_API bool ty_dispatch_cleanup(TyIsolate *, TyDeferred);
TY_API void ty_unwind(TyIsolate *);
#endif
TY_API void ty_return(TyIsolate *s, TyFrame *f, TyValue result);
TY_API void ty_run(TyIsolate *s, size_t fn, size_t n, const TyValue *args);
TY_API void ty_reset(TyIsolate *s);
TY_API TyIsolate *ty_isolate_new(void);
TY_API void ty_isolate_drop(TyIsolate *s);
TY_API int ty_main_call(TyIsolate *s, size_t fn);

static void ty_debit(TyIsolate *s, uint64_t n) {
    if (s->fuel < n)
        ty_fail(s, "T001 OutOfFuel");
    s->fuel -= n;
}
static void ty_tick(TyIsolate *s, size_t offset) {
    s->offset = offset;
    ty_debit(s, 1);
    if (s->heap.bytes > s->heap.threshold)
        ty_gc(s);
}
TY_API TyValue ty_import_text(TyIsolate *s, const uint8_t *data, size_t len, bool utf8);
#ifdef TY_SPLIT
extern TyValue ty_reflect(TyIsolate *, uint64_t, unsigned);
extern TyValue ty_json_decode(TyIsolate *, unsigned, TyValue);
extern TyValue ty_json_encode(TyIsolate *, unsigned, TyValue);
#endif

TY_API TyValue ty_end(TyIsolate *, TyObject *, bool);
TY_API TyValue ty_entry(TyIsolate *, TyObject *, TyValue);
TY_API TyValue ty_edit(TyIsolate *, TyValue, TyValue, const TyValue *);
TY_API TyValue ty_contains(TyIsolate *, TyObject *, TyValue, unsigned);
TY_API uint64_t ty_read_bytes(TyIsolate *, TyObject *, uint64_t, unsigned, bool);
TY_API TyValue ty_write_bytes(TyIsolate *, TyObject *, uint64_t, unsigned, bool, uint64_t);
TY_API uint64_t ty_search(TyIsolate *, TyObject *, TyObject *);
TY_API bool ty_affix(TyObject *, TyObject *, bool);
TY_API TyValue ty_split_replace(TyIsolate *, TyObject *, TyObject *, TyObject *);
TY_API TyValue ty_case(TyIsolate *, TyObject *, bool);
TY_API size_t ty_decimal(char out[384], double x, bool single);
TY_API TyValue ty_format_float(TyIsolate *, double, bool, int);
TY_API TyValue ty_quote(TyIsolate *, TyObject *);
TY_API TyValue ty_cell_get(TyIsolate *, TyObject *);
TY_API void ty_cell_set(TyIsolate *, TyObject *, TyValue);
TY_API TyValue ty_cell_project(TyIsolate *, TyValue, TyValue);
TY_API TyValue ty_cell_edit(TyIsolate *, TyObject *, TyValue, bool);
