TY_API _Noreturn void ty_fail(TyIsolate *s, const char *error) {
    s->error = error;
#if defined(TY_DEFER) && !defined(TY_RUST)
    ty_unwind(s);
#endif
    longjmp(s->escape, 1);
}
#ifdef TY_DEFER
TY_API void ty_defer(TyIsolate *s, TyFrame *f, size_t id, size_t n, const TyValue *args) {
    if (n > 4 || s->registered == 16) ty_fail(s, "T019 DeferLimit");
    TyDeferred *d = &s->deferred[s->registered++];
    *d = (TyDeferred){.owner=f, .id=id, .count=n, .offset=s->offset};
    if (n) memcpy(d->args, args, n * sizeof(TyValue));
}
static bool ty_cleanup(TyIsolate *s, unsigned index) {
    // Remove before invoking so a failed cleanup is never attempted twice.
    TyDeferred d = s->deferred[index];
    --s->registered;
    memmove(&s->deferred[index], &s->deferred[index+1],
            (s->registered-index) * sizeof(TyDeferred));
    return ty_dispatch_cleanup(s, d);
}
TY_API void ty_drain(TyIsolate *s, TyFrame *f, size_t n) {
    for (unsigned i = s->registered; i && n; ) {
        if (s->deferred[--i].owner != f) continue;
        --n;
        if (!ty_cleanup(s, i)) ty_fail(s, "T015 HostError");
    }
    if (n) ty_fail(s, "T019 DeferLimit");
}
TY_API void ty_unwind(TyIsolate *s) {
    while (s->registered)
        (void)ty_cleanup(s, s->registered-1);
}
#endif
TY_API void ty_check(TyIsolate *s, bool ok) {
    if (!ok)
        ty_fail(s, "T016 OutOfMemory");
}
TY_API bool ty_equal(const TyValue *a, const TyValue *b) {
    if (!a->obj || !b->obj)
        return a->obj == b->obj && a->bits == b->bits;
    if (a->obj->kind != TY_TEXT || b->obj->kind != TY_TEXT)
        return a->obj == b->obj;
    return a->obj->size == b->obj->size && !memcmp(a->obj->text, b->obj->text, a->obj->size);
}
TY_API size_t ty_hash(const TyValue *v) {
    uint64_t x = v->bits;
    if (v->obj)
        for (size_t i = 0; i < v->obj->size; i++)
            x = (x ^ v->obj->text[i]) * UINT64_C(1099511628211);
    x = (x ^ (x >> 30)) * UINT64_C(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)) * UINT64_C(0x94d049bb133111eb);
    return (size_t)(x ^ (x >> 31));
}
static void ty_free(TyObject *o) {
    if (o->kind == TY_NATIVE) {
        if (o->native.ptr) o->native.release(o->native.ptr);
    } else {
        TyMap_drop(&o->index);
    }
    TyVec_drop(&o->fields);
    free(o);
}
static const size_t ty_heap_limit = 64u << 20;

// FFI conversions own the storage through result import. A trap can bypass
// the normal release, so link every allocation into the reset path first.
TY_API void *ty_scratch(TyIsolate *s, size_t count, size_t width) {
    if (!count) return NULL;
    TyHeap *h = &s->heap;
    if (!width || count > (ty_heap_limit - sizeof(TyScratch)) / width)
        ty_fail(s, "T009 HeapLimit");
    size_t cost = sizeof(TyScratch) + count * width;
    if (cost > ty_heap_limit - h->bytes)
        ty_fail(s, "T009 HeapLimit");
    TyScratch *p = malloc(cost);
    ty_check(s, p != NULL);
    p->block.next = h->scratch;
    p->block.cost = cost;
    h->scratch = p;
    h->bytes += cost;
    return p + 1;
}
TY_API void ty_clear_scratch(TyHeap *h) {
    while (h->scratch) {
        TyScratch *p = h->scratch;
        h->scratch = p->block.next;
        h->bytes -= p->block.cost;
        free(p);
    }
}
TY_API void ty_clear(TyHeap *h) {
    ty_clear_scratch(h);
    while (h->first) {
        TyObject *o = h->first;
        h->first = o->next;
        ty_free(o);
    }
    h->bytes = h->threshold = 0;
}
static void ty_mark(TyObject **todo, TyValue v) {
    if (v.obj && !v.obj->marked) {
        v.obj->marked = true;
        v.obj->gray = *todo;
        *todo = v.obj;
    }
}
// Only between source instructions. All suspended frames and a completed
// parent's return value remain live until the task group drains.
TY_API void ty_gc(TyIsolate *s) {
    TyObject *todo = NULL;
    ty_mark(&todo, s->result);
#ifdef TY_PROVIDER_COUNT
    for (size_t i=0; i<TY_PROVIDER_COUNT; ++i)
        ty_mark(&todo, s->providers[i]);
#endif
#ifdef TY_DEFER
    for (unsigned i = 0; i < s->registered; ++i)
        for (size_t j = 0; j < s->deferred[i].count; ++j)
            ty_mark(&todo, s->deferred[i].args[j]);
#endif
    for (size_t t = 0; t < 32; t++)
        for (TyFrame *f = s->tasks[t]; f; f = f->caller)
            for (size_t j = 0; j < f->count; j++)
                ty_mark(&todo, f->r[j]);
    while (todo) {
        TyObject *o = todo;
        todo = o->gray;
        for (isize j = 0; j < o->fields.size; j++)
            ty_mark(&todo, o->fields.data[j]);
    }
    TyObject **link = &s->heap.first;
    while (*link) {
        TyObject *o = *link;
        if (o->marked) {
            o->marked = false;
            link = &o->next;
        } else {
            *link = o->next;
            s->heap.bytes -= o->charge;
            ty_free(o);
        }
    }
    s->heap.threshold = s->heap.bytes * 2 + 65536;
}
TY_API TyObject *ty_alloc(TyIsolate *s, TyHeap *h, enum TyKind kind, size_t n) {
    const size_t limit = ty_heap_limit;
    size_t unit = kind == TY_TEXT ? 1 : kind == TY_MAP ? 128 : sizeof(TyValue);
    if (n > (limit - sizeof(TyObject)) / unit)
        ty_fail(s, "T009 HeapLimit");
    size_t cost = sizeof(TyObject) + unit * n;
    if (cost > limit - h->bytes)
        ty_fail(s, "T009 HeapLimit");
    TyObject *o = calloc(1, sizeof(TyObject) + (kind == TY_TEXT ? n : 0));
    ty_check(s, o != NULL);
    o->next = h->first;
    h->first = o;
    o->kind = kind;
    o->size = n;
    h->bytes += cost;
    o->charge = cost;
    if (n && kind != TY_TEXT)
        ty_check(s, TyVec_reserve(&o->fields, (isize)n));
    return o;
}
TY_API TyValue ty_text(TyIsolate *s, const unsigned char *p, size_t n) {
    TyObject *o = ty_alloc(s, &s->heap, TY_TEXT, n);
    if (n)
        memcpy(o->text, p, n);
    return (TyValue){0, o};
}
TY_API TyValue ty_concat(TyIsolate *s, TyValue x, TyValue y) {
    TyObject *a = x.obj, *b = y.obj, *o = ty_alloc(s, &s->heap, TY_TEXT, a->size + b->size);
    memcpy(o->text, a->text, a->size);
    memcpy(o->text + a->size, b->text, b->size);
    return (TyValue){0, o};
}
TY_API void ty_append(TyIsolate *s, TyObject *o, TyValue v) {
    ty_check(s, TyVec_push(&o->fields, v) != NULL);
}
TY_API TyValue ty_record(TyIsolate *s, enum TyKind kind, size_t tag, size_t n,
                         const TyValue *values) {
    TyObject *o = ty_alloc(s, &s->heap, kind, n);
    for (size_t j = 0; j < n; j++)
        ty_append(s, o, values[j]);
    return (TyValue){tag, o};
}
// Cells keep the root alive. A projection holds its parent and a checked
// logical index. Rebuild immutable records and vectors before committing.
static TyValue ty_cell_access(TyIsolate *s, TyObject *cell, const TyValue *write) {
    TyValue parents[64];
    size_t indices[64], depth = 0;
    while (cell->size == 2) {
        if (depth == 64) ty_fail(s, "T002 StackLimit");
        ty_debit(s, 1);
        uint64_t index = cell->fields.data[1].bits;
        if (index > SIZE_MAX) ty_fail(s, "T012 Bounds");
        indices[depth++] = (size_t)index;
        cell = cell->fields.data[0].obj;
    }
    TyValue value = cell->fields.data[0];
    for (size_t i = depth; i-- > 0;) {
        if (indices[i] >= value.obj->size) ty_fail(s, "T012 Bounds");
        parents[i] = value;
        value = value.obj->fields.data[indices[i]];
    }
    if (write) {
        TyValue next = *write;
        for (size_t i = 0; i < depth; ++i) {
            TyObject *old = parents[i].obj;
            ty_debit(s, old->size);
            TyValue copy = ty_record(s, old->kind, parents[i].bits, old->size, old->fields.data);
            copy.obj->fields.data[indices[i]] = next;
            next = copy;
        }
        cell->fields.data[0] = next;
    }
    return value;
}
TY_API TyValue ty_cell_get(TyIsolate *s, TyObject *cell) {
    if (cell->size == 1) return cell->fields.data[0];
    return ty_cell_access(s, cell, NULL);
}
TY_API void ty_cell_set(TyIsolate *s, TyObject *cell, TyValue value) {
    if (cell->size == 1) cell->fields.data[0] = value;
    else ty_cell_access(s, cell, &value);
}
TY_API TyValue ty_cell_project(TyIsolate *s, TyValue parent, TyValue index) {
    TyValue ref = ty_record(s, TY_CELL, 0, 2, (TyValue[]){parent, index});
    ty_cell_get(s, ref.obj);
    return ref;
}
TY_API TyValue ty_join(TyIsolate *s, size_t n, const TyValue *parts, TyObject *sep) {
    size_t len = 0;
    if (sep && n>1) {
        if (sep->size > SIZE_MAX/(n-1)) ty_fail(s, "T009 HeapLimit");
        len=sep->size*(n-1);
    }
    for (size_t i = 0; i < n; i++) {
        if (parts[i].obj->size > SIZE_MAX - len)
            ty_fail(s, "T009 HeapLimit");
        len += parts[i].obj->size;
    }
    ty_debit(s,len);
    TyObject *o = ty_alloc(s, &s->heap, TY_TEXT, len);
    size_t at = 0;
    for (size_t i = 0; i < n; i++) {
        if (i && sep) {
            memcpy(o->text+at,sep->text,sep->size);
            at+=sep->size;
        }
        TyObject *part = parts[i].obj;
        memcpy(o->text + at, part->text, part->size);
        at += part->size;
    }
    return (TyValue){0, o};
}
TY_API unsigned ty_width(uint64_t code) {
    if (code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff))
        return 0;
    return code < 128 ? 1 : code < 2048 ? 2 : code < 65536 ? 3 : 4;
}
// Reject overlong forms, surrogates, truncated sequences and bad continuations.
static unsigned ty_decode(const unsigned char *p, size_t n, uint32_t *out) {
    if (!n)
        return 0;
    unsigned b = *p;
    unsigned w = b < 128 ? 1 : b < 194 ? 0 : b < 224 ? 2 : b < 240 ? 3 : b < 245 ? 4 : 0;
    if (!w || n < w)
        return 0;
    uint32_t code = w == 1 ? b : b & (127u >> w);
    for (unsigned i = 1; i < w; i++) {
        if ((p[i] & 192) != 128)
            return 0;
        code = (code << 6) | (p[i] & 63);
    }
    *out = code;
    return ty_width(code) == w ? w : 0;
}
TY_API TyValue ty_utf8(TyIsolate *s, TyValue data) {
    TyObject *o = data.obj;
    for (size_t i = 0; i < o->size;) {
        uint32_t code;
        unsigned width = ty_decode(o->text + i, o->size - i, &code);
        if (!width) {
            TyValue err = ty_text(s, (const unsigned char *)"invalid UTF-8", 13);
            return ty_record(s, TY_RECORD, 1, 1, &err);
        }
        i += width;
    }
    return ty_record(s, TY_RECORD, 0, 1, &data);
}
TY_API TyValue ty_scalar(TyIsolate *s, TyObject *o, uint64_t at, bool reverse) {
    if (at > o->size || (reverse && !at))
        ty_fail(s, "T012 Bounds");
    size_t i = (size_t)at;
    if (reverse) {
        i--;
        while (i && at - i < 4 && (o->text[i] & 192) == 128)
            i--;
    }
    uint32_t code;
    unsigned w = ty_decode(o->text + i, o->size - i, &code);
    if (!w || (reverse && i + w != at))
        ty_fail(s, "T012 Bounds");
    return ty_num(code);
}

TY_API void ty_index(TyIsolate *s, TyObject *o) {
    for (size_t j = 0; j < o->size && j < 2 * TY_INDEX_KEYS; j += 2)
        ty_check(s, TyMap_insert(&o->index, o->fields.data[j], j).ref != NULL);
}
TY_API size_t ty_find(TyObject *o, TyValue key) {
    const TyMap_value *p = TyMap_get(&o->index, key);
    if (p)
        return p->second;
    for (size_t j = 2 * TY_INDEX_KEYS; j < o->size; j += 2)
        if (ty_equal(&key, &o->fields.data[j]))
            return j;
    return SIZE_MAX;
}
TY_API TyValue ty_map_literal(TyIsolate *s, size_t n, const TyValue *values) {
    TyObject *o = ty_alloc(s, &s->heap, TY_MAP, n);
    o->size = 0; // Count only initialized fields, not reserved capacity.
    for (size_t i = 0; i < n; i += 2) {
        size_t at = ty_find(o, values[i]);
        if (at != SIZE_MAX) {
            o->fields.data[at + 1] = values[i + 1];
            continue;
        }
        at = o->size;
        ty_append(s, o, values[i]);
        ty_append(s, o, values[i + 1]);
        o->size += 2;
        if (at < 2 * TY_INDEX_KEYS)
            ty_check(s, TyMap_insert(&o->index, values[i], at).ref != NULL);
    }
    return (TyValue){0, o};
}
TY_API TyValue ty_update(TyIsolate *s, TyValue old, TyValue key, TyValue value) {
    TyObject *a = old.obj;
    bool map = a->kind == TY_MAP;
    size_t at = map ? ty_find(a, key) : SIZE_MAX;
    TyObject *o = ty_alloc(s, &s->heap, a->kind, a->size + (at != SIZE_MAX ? 0 : map ? 2 : 1));
    for (size_t j = 0; j < a->size; j++)
        ty_append(s, o, a->fields.data[j]);
    if (at != SIZE_MAX)
        o->fields.data[at + 1] = value;
    else {
        if (map)
            ty_append(s, o, key);
        ty_append(s, o, value);
    }
    if (map)
        ty_index(s, o);
    return (TyValue){0, o};
}
TY_API TyValue ty_get(TyIsolate *s, TyValue a, TyValue k, int part) {
    TyObject *o = a.obj;
    uint64_t i = k.bits;
    if (o->kind == TY_MAP) {
        if (part < 0) {
            i = ty_find(o, k);
            if (i == SIZE_MAX)
                ty_fail(s, "T012 Bounds");
            i++;
        } else {
            if (i >= o->size / 2)
                ty_fail(s, "T012 Bounds");
            i = i * 2 + (unsigned)part;
        }
    }
    if (i >= o->size)
        ty_fail(s, "T012 Bounds");
    return o->kind == TY_TEXT ? ty_num(o->text[i]) : o->fields.data[i];
}
TY_API TyValue ty_project(TyIsolate *s, TyValue a, unsigned part) {
    TyObject *o = a.obj, *out = ty_alloc(s, &s->heap, TY_VEC, o->size / 2);
    for (size_t i = part; i < o->size; i += 2)
        ty_append(s, out, o->fields.data[i]);
    return (TyValue){0, out};
}

// The sort key transform is reversible, including the IEEE total order
// for -0 and NaNs. No per-thread comparator state is needed.
TY_API bool ty_less(const TyValue *a, const TyValue *b) {
    if (!a->obj)
        return a->bits < b->bits;
    size_t x = a->obj->size, y = b->obj->size;
    int cmp = memcmp(a->obj->text, b->obj->text, x < y ? x : y);
    return cmp < 0 || (!cmp && x < y);
}
static uint64_t ty_key(uint64_t x, unsigned mode, bool inverse) {
    if (mode == 1)
        return x ^ (UINT64_C(1) << 63);
    if (mode == 32 || mode == 64) {
        uint64_t sign = UINT64_C(1) << (mode - 1);
        return x ^ (((x & sign) != 0) != inverse ? sign | (sign - 1) : sign);
    }
    return x;
}
TY_API TyValue ty_sort(TyIsolate *s, TyValue src, unsigned mode) {
    TyObject *o = src.obj;
    size_t cost = o->size;
    for (size_t n = o->size; n > 1; n /= 2)
        cost += o->size;
    ty_debit(s, cost);
    TyValue result = ty_record(s, TY_VEC, 0, o->size, o->fields.data);
    TyVec *v = &result.obj->fields;
    for (isize i = 0; i < v->size; i++)
        v->data[i].bits = ty_key(v->data[i].bits, mode, false);
    if (v->size > 1)
        TyVec_sort(v);
    for (isize i = 0; i < v->size; i++)
        v->data[i].bits = ty_key(v->data[i].bits, mode, true);
    return result;
}
TY_API TyValue ty_slice(TyIsolate *s, TyValue src, uint64_t start, uint64_t end, bool utf8,
                        bool reverse) {
    TyObject *o = src.obj;
    if (start > end || end > o->size)
        ty_fail(s, "T012 Bounds");
    if (o->kind == TY_TEXT) {
        if (utf8 && ((start < o->size && (o->text[start] & 192) == 128) ||
                     (end < o->size && (o->text[end] & 192) == 128)))
            ty_fail(s, "T012 Bounds");
        return ty_text(s, o->text + start, (size_t)(end - start));
    }
    TyObject *v = ty_alloc(s, &s->heap, TY_VEC, (size_t)(end - start));
    for (size_t j = 0; j < v->size; j++)
        ty_append(s, v, o->fields.data[reverse ? end - 1 - j : start + j]);
    return (TyValue){0, v};
}

TY_API void ty_enqueue(TyIsolate *s, unsigned t) { s->queue[(s->front + s->count++) % 32] = t; }
TY_API void ty_enter(TyIsolate *s, unsigned task, size_t fn, size_t dest, size_t n,
                     const TyValue *args) {
    TyFrame *prev = s->tasks[task];
    if (prev && prev->depth >= 128)
        ty_fail(s, "T002 StackLimit");
    size_t count = ty_regs(fn);
    TyFrame *f = calloc(1, sizeof *f + count * sizeof(TyValue));
    ty_check(s, f != NULL);
    f->caller = prev;
    f->dest = dest;
    f->fn = fn;
    f->count = count;
    f->depth = prev ? prev->depth + 1 : 1;
    if (n)
        memcpy(f->r, args, n * sizeof(TyValue));
    s->tasks[task] = f;
}
TY_API void ty_spawn(TyIsolate *s, size_t fn, size_t n, const TyValue *args) {
    // Lane zero stays reserved for the group result.
    for (unsigned t = 1; t < 32; t++)
        if (!s->tasks[t]) {
            ty_enter(s, t, fn, 0, n, args);
            ty_enqueue(s, t);
            return;
        }
    ty_fail(s, "T017 TaskLimit");
}
TY_API void ty_return(TyIsolate *s, TyFrame *f, TyValue result) {
    if (f->caller)
        f->caller->r[f->dest] = result;
    else if (!s->current)
        s->result = result;
    s->tasks[s->current] = f->caller;
    free(f);
}
static void ty_drive(TyIsolate *s) {
    while (s->count) {
        s->current = s->queue[s->front];
        s->front = (s->front + 1) % 32;
        s->count--;
        while (s->tasks[s->current]) {
            TyFrame *f = s->tasks[s->current];
            // Yield enqueues precisely this lane and ends the current turn.
            s->yielded = false;
            ty_step(s, f);
            if (s->yielded)
                break;
        }
#ifdef TY_SELECT_SITES
        // Return to the executor after a cooperative turn when other
        // lanes are waiting. Runnable work requests another poll.
        if (s->parked && s->yielded && !s->waits[s->current].count)
            break;
#endif
    }
}
TY_API void ty_run(TyIsolate *s, size_t fn, size_t n, const TyValue *args) {
    ty_enter(s, 0, fn, 0, n, args);
    ty_enqueue(s, 0);
    ty_drive(s);
}
TY_API void ty_reset(TyIsolate *s) {
    for (size_t t = 0; t < 32; t++)
        while (s->tasks[t]) {
            TyFrame *f = s->tasks[t];
            s->tasks[t] = f->caller;
            free(f);
        }
    ty_clear(&s->heap);
    s->result = ty_num(0);
    s->front = s->count = 0;
    s->offset = 0;
    s->error = NULL;
    s->fuel = ty_budget();
}
// Each operation starts a fresh task group. No script objects survive a
// group except those explicitly copied into a message.
TY_API TyIsolate *ty_isolate_new(void) { return calloc(1, sizeof(TyIsolate)); }
TY_API void ty_isolate_drop(TyIsolate *s) {
    if (s) {
        ty_reset(s);
        free(s);
    }
}
TY_API int ty_main_call(TyIsolate *s, size_t fn) {
    ty_reset(s);
    if (setjmp(s->escape))
        return 2;
    ty_run(s, fn, 0, NULL);
    return 0;
}

TY_API TyValue ty_import_text(TyIsolate *s, const uint8_t *data, size_t len, bool utf8) {
    if (len && !data)
        ty_fail(s, "T015 HostError");
    ty_debit(s, len);
    TyValue v = ty_text(s, data, len);
    if (utf8) {
        for (size_t i = 0; i < len;) {
            uint32_t code;
            unsigned width = ty_decode(v.obj->text + i, len - i, &code);
            if (!width)
                ty_fail(s, "T015 HostError");
            i += width;
        }
    }
    return v;
}

TY_API TyValue ty_trim(TyIsolate *s, TyObject *o, bool left, bool right) {
    size_t start = 0, end = 0;
    for (size_t i = 0; i < o->size;) {
        uint32_t c;
        unsigned n = ty_decode(o->text+i, o->size-i, &c);
        if (!n) ty_fail(s, "T015 HostError");
        // Unicode White_Space, as used by Rust str::trim.
        bool space = (c>=9 && c<=13) || c==32 || c==0x85 || c==0xa0 || c==0x1680 ||
                     (c>=0x2000 && c<=0x200a) || c==0x2028 || c==0x2029 ||
                     c==0x202f || c==0x205f || c==0x3000;
        if (space && i==start && left) start+=n;
        i+=n;
        if (!space || !right) end=i;
    }
    return ty_text(s,o->text+start,end>start?end-start:0);
}
