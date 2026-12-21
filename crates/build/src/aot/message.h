// Routes are checked by the Tyle compiler. Messages own all of their data.
// Send and receive borrow separate isolates and never share their GC roots.
typedef struct {
    size_t producer, handler, arity;
} TyRoute;
// ROUTES
typedef struct {
    TyHeap heap;
    const TyRoute *module;
    size_t route;
    TyValue value;
} TyMessage;
typedef struct {
    size_t nodes, bytes;
} TyBudget;
static TyValue ty_copy(TyIsolate *s, TyHeap *heap, TyValue v, TyBudget *b, unsigned depth) {
    if (!depth || !b->nodes)
        ty_fail(s, "T009 HeapLimit");
    b->nodes--;
    if (!v.obj)
        return v;
    TyObject *a = v.obj;
    if (a->kind == TY_CELL || a->kind == TY_CLOSURE || a->kind == TY_NATIVE)
        ty_fail(s, "T013 PermissionDenied");
    if (a->kind == TY_TEXT) {
        if (a->size > b->bytes)
            ty_fail(s, "T009 HeapLimit");
        b->bytes -= a->size;
    } else if (a->size > b->nodes)
        ty_fail(s, "T009 HeapLimit");
    TyObject *o = ty_alloc(s, heap, a->kind, a->size);
    if (a->kind == TY_TEXT)
        memcpy(o->text, a->text, a->size);
    else
        for (size_t j = 0; j < a->size; j++)
            ty_append(s, o, ty_copy(s, heap, a->fields.data[j], b, depth - 1));
    if (o->kind == TY_MAP)
        ty_index(s, o);
    return (TyValue){v.bits, o};
}
static void ty_message_drop(TyMessage *m) {
    if (m) {
        ty_clear(&m->heap);
        free(m);
    }
}
static int ty_send(TyIsolate *s, size_t route, int64_t input, TyMessage **out) {
    ty_reset(s);
    *out = NULL;
    if (setjmp(s->escape)) {
        ty_message_drop(*out);
        *out = NULL;
        return 2;
    }
    if (route >= TY_ROUTE_COUNT)
        ty_fail(s, "T004 SignatureMismatch");
    TyRoute r = ty_routes[route];
    TyValue arg = ty_num((uint64_t)input);
    ty_run(s, r.producer, r.arity, &arg);
    *out = calloc(1, sizeof(TyMessage));
    ty_check(s, *out != NULL);
    (*out)->route = route;
    (*out)->module = ty_routes;
    TyBudget b = {65536, 1u << 20};
    (*out)->value = ty_copy(s, &(*out)->heap, s->result, &b, 64);
    return 0;
}
// Consumes the message, including when the handler traps.
static int ty_receive(TyIsolate *s, TyMessage *m, int64_t *out) {
    ty_reset(s);
    if (setjmp(s->escape)) {
        ty_message_drop(m);
        return 2;
    }
    if (!m || m->module != ty_routes || m->route >= TY_ROUTE_COUNT)
        ty_fail(s, "T004 SignatureMismatch");
    TyBudget b = {65536, 1u << 20};
    TyValue arg = ty_copy(s, &s->heap, m->value, &b, 64);
    ty_run(s, ty_routes[m->route].handler, 1, &arg);
    *out = (int64_t)s->result.bits;
    ty_message_drop(m);
    return 0;
}

#ifdef TY_PTHREADS
#include <pthread.h>
// A host-selected bounded worker group. Inputs and outputs are disjoint
// arrays. Each worker exclusively owns its isolate and one lane of results.
typedef struct {
    const int64_t *inputs;
    int64_t *outputs;
    size_t route, start, stride, length;
    int status;
} TyLane;

static void *ty_worker(void *arg) {
    TyLane *lane = arg;
    TyIsolate *sender = ty_isolate_new(), *worker = ty_isolate_new();
    if (!sender || !worker)
        lane->status = 1;
    for (size_t i = lane->start; !lane->status && i < lane->length; i += lane->stride) {
        TyMessage *msg = NULL;
        lane->status = ty_send(sender, lane->route, lane->inputs[i], &msg);
        if (!lane->status)
            lane->status = ty_receive(worker, msg, &lane->outputs[i]);
    }
    ty_isolate_drop(sender);
    ty_isolate_drop(worker);
    return NULL;
}

// Join every started thread on failure. Outputs are valid only on success.
static int ty_parallel_map(size_t route, const int64_t *inputs, int64_t *outputs, size_t n,
                           size_t workers) {
    if (!workers || workers > 32 || route >= TY_ROUTE_COUNT || n > SIZE_MAX / sizeof(int64_t))
        return 1;
    if (workers > n)
        workers = n;
    pthread_t threads[32];
    TyLane lanes[32];
    size_t started = 0;
    for (; started < workers; started++) {
        lanes[started] = (TyLane){inputs, outputs, route, started, workers, n, 0};
        if (pthread_create(&threads[started], NULL, ty_worker, &lanes[started]))
            break;
    }
    int status = started != workers;
    for (size_t j = 0; j < started; j++) {
        if (pthread_join(threads[j], NULL))
            abort();
        if (!status)
            status = lanes[j].status;
    }
    return status;
}
#endif
