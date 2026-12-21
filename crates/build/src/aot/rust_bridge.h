// This ABI is private to one generated Rust/C pair.
static TyRaw ty_raw(TyValue v) {
    if (!v.obj) return (TyRaw){.bits = v.bits};
    if (v.obj->kind == TY_TEXT)
        return (TyRaw){v.bits, v.obj->text, v.obj->size, NULL, 1};
    // Outbound collections borrow C fields. Only C knows the TyValue layout.
    return (TyRaw){v.bits, NULL, v.obj->size, v.obj->fields.data,
                   v.obj->kind == TY_VEC ? 3 : v.obj->kind == TY_MAP ? 4 : v.obj->kind == TY_CLOSURE ? 6 : 2};
}
TyRaw TY_PREFIX_field(TyRaw v, size_t i) {
    if (!v.fields || i >= v.len) return (TyRaw){0};
    return ty_raw(((const TyValue *)v.fields)[i]);
}
// Inbound collections point into Rust's per-call arena. No GC runs until
// the next script instruction. Every allocation is linked to the isolate.
static TyValue ty_load_raw(TyIsolate *s, TyRaw raw) {
    if (!raw.kind) return ty_num(raw.bits);
    if (raw.kind == 1) return ty_import_text(s, raw.data, raw.len, false);
    ty_debit(s, raw.len);
    enum TyKind kind = raw.kind == 3 ? TY_VEC : raw.kind == 4 ? TY_MAP : raw.kind == 6 ? TY_CLOSURE : TY_RECORD;
    TyObject *obj = ty_alloc(s, &s->heap, kind, raw.len);
    const TyRaw *fields = raw.fields;
    for (size_t i = 0; i < raw.len; ++i)
        ty_append(s, obj, ty_load_raw(s, fields[i]));
    if (kind == TY_MAP) ty_index(s, obj);
    return (TyValue){raw.bits, obj};
}
static TyValue ty_rust_import(TyIsolate *s, size_t which, const TyRaw *args) {
    TyRaw out = {0};
    if (!s->callback(s->context, which, args, &out))
        ty_fail(s, "T015 HostError");
    return ty_load_raw(s, out);
}
#ifdef TY_PROVIDER_COUNT
static TyValue ty_provider(TyIsolate *s, size_t slot) {
    // Both Ok and Err are records. A null object means not queried yet.
    TyValue *v = &s->providers[slot];
    if (!v->obj) *v = ty_rust_import(s, SIZE_MAX-3-slot, NULL);
    return *v;
}
#endif
TY_API bool ty_dispatch_cleanup(TyIsolate *s, TyDeferred d) {
    // C_CLEANUPS
    TyRaw args[4], ignored;
    for (size_t i = 0; i < d.count; ++i) args[i] = ty_raw(d.args[i]);
    s->offset = d.offset;
    return s->callback(s->context, d.id, args, &ignored);
}
void TY_PREFIX_drop(void *p) { ty_isolate_drop(p); }

#ifdef TY_SELECT_SITES
static TyRaw ty_request(TyIsolate *s, size_t op, uint64_t id) {
    TyRaw input = {.bits=id}, out = {0};
    if (!s->callback(s->context, op, &input, &out))
        ty_fail(s, "T015 HostError");
    return out;
}
static void ty_cancel(TyIsolate *s, TyValue *v) {
    if (v->bits) {
        ty_request(s, SIZE_MAX-1, v->bits);
        *v = ty_num(0);
        --s->handles;
    }
}
// A named handle survives losing a race. Only the selected handle is consumed.
// An anonymous operation belongs to this select, even on the fallback path.
static bool ty_poll_wait(TyIsolate *s) {
    TyWait *w = &s->waits[s->current];
    TyFrame *f = s->tasks[s->current];
    size_t winner = SIZE_MAX;
    for (size_t i = 0; i < w->count; ++i) {
        size_t j = (s->cursor[w->site] + i) % w->count;
        TyCase c = w->cases[j];
        s->offset = c.offset;
        TyRaw result = ty_request(s, SIZE_MAX, c.id);
        if (result.kind == 5) continue; // Poll::Pending
        f->r[c.dest] = ty_load_raw(s, result);
        f->pc = c.target;
        if (c.handle != SIZE_MAX) {
            f->r[c.handle] = ty_num(0);
            --s->handles;
        }
        s->cursor[w->site] = (unsigned char)((j + 1) % w->count);
        winner = j;
        break;
    }
    if (winner == SIZE_MAX) {
        if (w->fallback == SIZE_MAX) return false;
        f->pc = w->fallback;
    }
    for (size_t j = 0; j < w->count; ++j)
        if (j != winner && w->cases[j].handle == SIZE_MAX)
            ty_request(s, SIZE_MAX-1, w->cases[j].id);
    w->count = 0;
    return true;
}
static void ty_await(TyIsolate *s, size_t count, size_t site, size_t fallback) {
    TyWait *w = &s->waits[s->current];
    w->count = count;
    w->site = site;
    w->fallback = fallback;
    if (!ty_poll_wait(s)) {
        ++s->parked;
        s->yielded = true;
    }
}
#endif

// Each poll has a fresh C error boundary. No suspended frame contains a
// native stack address or a borrow of the Rust task context.
void TY_PREFIX_reset(void *state, void *context) {
    TyIsolate *s = state;
    if (!s) return;
    // Cancellation and trap unwinding never jump across Rust. Only use
    // the live context supplied by the dropping invocation.
    if (context) {
        s->context = context;
        ty_unwind(s);
    }
    s->registered = 0;
    ty_reset(s);
    s->context = NULL;
    s->callback = NULL;
#ifdef TY_PROVIDER_COUNT
    memset(s->providers, 0, sizeof s->providers);
#endif
#ifdef TY_SELECT_SITES
    s->handles = s->parked = 0;
    for (unsigned i = 0; i < 32; ++i) s->waits[i].count = 0;
    memset(s->cursor, 0, sizeof s->cursor);
#endif
}

bool TY_PREFIX_poll(void **state, bool first, size_t fn, void *context, TyCallback callback, const TyRaw *in,
                    size_t count, TyRaw *out, const char **error, size_t *offset, bool *again) {
    if (!*state) *state = ty_isolate_new();
    TyIsolate *s = *state;
    if (!s) {
        *error = "T016 OutOfMemory";
        return true;
    }
    if (first) TY_PREFIX_reset(s, NULL);
    s->context = context;
    s->callback = callback;
    if (setjmp(s->escape)) {
        *error = s->error;
        *offset = s->offset;
        return true;
    }
    if (first) {
        TyValue args[TY_MAX_ARGS];
        for (size_t i = 0; i < count; i++)
            args[i] = ty_load_raw(s, in[i]);
        ty_run(s, fn, count, args);
    }
#ifdef TY_SELECT_SITES
    else {
        for (unsigned i = 0; i < 32; i++) {
            if (!s->waits[i].count) continue;
            s->current = i;
            if (ty_poll_wait(s)) {
                --s->parked;
                ty_enqueue(s, i);
            }
        }
        ty_drive(s);
    }
    if (s->parked || s->count) {
        s->context = NULL;
        *again = s->count != 0;
        return false;
    }
#else
    (void)again;
#endif
    *out = ty_raw(s->result);
    return true;
}
