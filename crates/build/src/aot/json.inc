// All temporaries live on the isolate heap. Collection only runs at the next
// instruction, so partially decoded values need no auxiliary root stack.
typedef struct {
    TyIsolate *s;
    const uint8_t *p, *end;
} JsonReader;
static int json_peek(JsonReader *r) { return r->p == r->end ? -1 : *r->p; }
static void json_ws(JsonReader *r) {
    while (r->p < r->end && (*r->p == ' ' || *r->p == '\t' || *r->p == '\n' || *r->p == '\r'))
        ++r->p;
}
static bool json_take(JsonReader *r, int c) {
    json_ws(r);
    if (json_peek(r) != c)
        return false;
    ++r->p;
    return true;
}
static bool json_word(JsonReader *r, const char *word) {
    size_t n = strlen(word);
    if ((size_t)(r->end - r->p) < n || memcmp(r->p, word, n))
        return false;
    r->p += n;
    return true;
}
static bool json_hex(JsonReader *r, unsigned *value) {
    *value = 0;
    for (int i = 0; i < 4; ++i) {
        int c = json_peek(r);
        if (c >= '0' && c <= '9')
            c -= '0';
        else if (c >= 'a' && c <= 'f')
            c -= 'a' - 10;
        else if (c >= 'A' && c <= 'F')
            c -= 'A' - 10;
        else
            return false;
        *value = *value * 16 + (unsigned)c;
        ++r->p;
    }
    return true;
}
static bool json_string(JsonReader *r, TyValue *out) {
    if (!json_take(r, '"'))
        return false;
    const uint8_t *end = r->p;
    while (end < r->end && *end != '"') {
        if (*end == '\\' && ++end == r->end)
            return false;
        ++end;
    }
    if (end == r->end)
        return false;
    // Escapes can only shrink the UTF-8 byte count.
    TyObject *o = ty_alloc(r->s, &r->s->heap, TY_TEXT, (size_t)(end - r->p));
    uint8_t *p = o->text;
    while (r->p < end) {
        unsigned c = *r->p++;
        if (c < 32)
            return false;
        if (c != '\\') {
            *p++ = (uint8_t)c;
            continue;
        }
        switch (c = *r->p++) {
        case '"':
        case '\\':
        case '/':
            *p++ = (uint8_t)c;
            break;
        case 'b':
            *p++ = '\b';
            break;
        case 'f':
            *p++ = '\f';
            break;
        case 'n':
            *p++ = '\n';
            break;
        case 'r':
            *p++ = '\r';
            break;
        case 't':
            *p++ = '\t';
            break;
        case 'u': {
            if (!json_hex(r, &c))
                return false;
            if (c >= 0xd800 && c <= 0xdbff) {
                unsigned low;
                if (!json_word(r, "\\u") || !json_hex(r, &low) || low < 0xdc00 || low > 0xdfff)
                    return false;
                c = 0x10000 + (c - 0xd800) * 1024 + low - 0xdc00;
            }
            unsigned width = ty_width(c);
            if (!width)
                return false;
            for (unsigned i = width - 1; i; --i) {
                p[i] = (uint8_t)(0x80 | (c & 63));
                c >>= 6;
            }
            *p = (uint8_t)(c | (width == 1 ? 0 : width == 2 ? 0xc0 : width == 3 ? 0xe0 : 0xf0));
            p += width;
            break;
        }
        default:
            return false;
        }
    }
    r->p = end + 1;
    o->size = (size_t)(p - o->text);
    *out = (TyValue){0, o};
    return true;
}

static bool json_digits(JsonReader *r) {
    const uint8_t *start = r->p;
    while (json_peek(r) >= '0' && json_peek(r) <= '9')
        ++r->p;
    return r->p != start;
}
static bool json_number(JsonReader *r, const TyJsonType *t, TyValue *out) {
    const uint8_t *start = r->p;
    bool negative = json_peek(r) == '-';
    if (negative)
        ++r->p;
    const uint8_t *digits = r->p;
    if (json_peek(r) == '0')
        ++r->p;
    else if (!json_digits(r))
        return false;
    if (t->kind == J_INT || t->kind == J_UINT) {
        if (negative && (t->kind == J_UINT || *digits == '0'))
            return false;
        uint64_t n = 0, max = t->limit + (uint64_t)negative;
        for (; digits < r->p; ++digits) {
            unsigned d = *digits - '0';
            if (n > (max - d) / 10)
                return false;
            n = n * 10 + d;
        }
        *out = ty_num(negative ? 0 - n : n);
        return true;
    }
    if (json_peek(r) == '.') {
        ++r->p;
        if (!json_digits(r))
            return false;
    }
    if (json_peek(r) == 'e' || json_peek(r) == 'E') {
        ++r->p;
        if (json_peek(r) == '+' || json_peek(r) == '-')
            ++r->p;
        if (!json_digits(r))
            return false;
    }
    // JSON always uses a dot. Convert only the validated decimal separator
    // to the host's numeric locale without changing the process locale.
    size_t n = (size_t)(r->p - start);
    const uint8_t *dot = memchr(start, '.', n);
    char decimal[32];
    int digits_written = dot ? snprintf(decimal, sizeof decimal, "%.1f", 0.5) : 3;
    if (digits_written < 3 || digits_written >= (int)sizeof decimal)
        return false;
    size_t extra = (size_t)(digits_written - 3);
    char local[64], *end;
    char *tmp = n + extra < sizeof local
                    ? local
                    : (char *)ty_alloc(r->s, &r->s->heap, TY_TEXT, n + extra + 1)->text;
    if (dot) {
        size_t before = (size_t)(dot - start);
        memcpy(tmp, start, before);
        memcpy(tmp + before, decimal + 1, extra + 1);
        memcpy(tmp + before + extra + 1, dot + 1, n - before - 1);
        n += extra;
    } else
        memcpy(tmp, start, n);
    tmp[n] = 0;
    double x = strtod(tmp, &end);
    if (end != tmp + n || !isfinite(x))
        return false;
    if (t->kind == J_F32 && !isfinite((float)x))
        return false;
    *out = t->kind == J_F32 ? ty_single((float)x) : ty_float(x);
    return true;
}
static bool json_name(TyJsonText name, TyValue key) {
    return name.n == key.obj->size && !memcmp(name.p, key.obj->text, name.n);
}
static bool json_read(JsonReader *, unsigned, unsigned, TyValue *);

static bool json_collection(JsonReader *r, const TyJsonType *t, unsigned depth, TyValue *out) {
    bool map = t->kind == J_MAP;
    int close = map ? '}' : ']';
    if (!json_take(r, map ? '{' : '['))
        return false;
    TyIsolate *s = r->s;
    TyObject *o = ty_alloc(s, &s->heap, map ? TY_MAP : TY_VEC, 0);
    if (!json_take(r, close)) {
        do {
            TyValue key, v;
            size_t cost = map ? 256 : sizeof(TyValue);
            if (s->heap.bytes > (64u << 20) - cost)
                ty_fail(s, "T009 HeapLimit");
            s->heap.bytes += cost;
            o->charge += cost;
            if (map) {
                if (!json_string(r, &key) || !json_take(r, ':'))
                    return false;
                // Beyond the STC probe limit the runtime uses a linear tail.
                if (o->size > (2 * TY_INDEX_KEYS))
                    ty_debit(s, (o->size - (2 * TY_INDEX_KEYS)) / 2);
                if (ty_find(o, key) != SIZE_MAX)
                    return false;
                if (o->size < (2 * TY_INDEX_KEYS))
                    ty_check(s, TyMap_insert(&o->index, key, o->size).ref != NULL);
                ty_append(s, o, key);
            }
            if (!json_read(r, t->element, depth + 1, &v))
                return false;
            ty_append(s, o, v);
            o->size += map ? 2 : 1;
        } while (json_take(r, ','));
        if (!json_take(r, close))
            return false;
    }
    *out = (TyValue){0, o};
    return true;
}

static bool json_payload(JsonReader *r, const TyJsonVariant *v, unsigned depth, TyObject *o) {
    if (v->shape == J_TUPLE) {
        bool wrapped = v->count != 1;
        if (wrapped && !json_take(r, '['))
            return false;
        for (size_t i = 0; i < v->count; ++i) {
            TyValue item;
            if (i && !json_take(r, ','))
                return false;
            if (!json_read(r, v->fields[i].type, depth + 1, &item))
                return false;
            ty_append(r->s, o, item);
        }
        return !wrapped || json_take(r, ']');
    }
    if (!json_take(r, '{') || v->count > 256)
        return false;
    bool seen[256] = {false};
    for (size_t i = 0; i < v->count; ++i)
        ty_append(r->s, o, ty_num(0));
    if (!json_take(r, '}')) {
        do {
            TyValue key;
            if (!json_string(r, &key) || !json_take(r, ':'))
                return false;
            size_t i = 0;
            while (i < v->count && !json_name(v->fields[i].name, key))
                ++i;
            if (i == v->count || seen[i])
                return false;
            seen[i] = true;
            if (!json_read(r, v->fields[i].type, depth + 1, &o->fields.data[i]))
                return false;
        } while (json_take(r, ','));
        if (!json_take(r, '}'))
            return false;
    }
    for (size_t i = 0; i < v->count; ++i) {
        if (seen[i])
            continue;
        const TyJsonField *f = &v->fields[i];
        if (f->scalar)
            o->fields.data[i] = ty_num(f->bits);
        else if (f->text.p) {
            ty_debit(r->s, f->text.n);
            o->fields.data[i] = ty_text(r->s, (const uint8_t *)f->text.p, f->text.n);
        } else if (ty_schema[f->type].kind == J_OPTION)
            o->fields.data[i] = ty_record(r->s, TY_RECORD, 1, 0, NULL);
        else
            return false;
    }
    return true;
}

static bool json_read(JsonReader *r, unsigned type, unsigned depth, TyValue *out) {
    if (depth > 48)
        ty_fail(r->s, "T009 HeapLimit");
    json_ws(r);
    const TyJsonType *t = &ty_schema[type];
    size_t tag = 0;
    bool tagged = false;
    switch (t->kind) {
    case J_STR:
        return json_string(r, out);
    case J_BOOL:
        *out = ty_num(json_peek(r) == 't');
        return json_word(r, out->bits ? "true" : "false");
    case J_INT:
    case J_UINT:
    case J_F32:
    case J_F64:
        return json_number(r, t, out);
    case J_MAP:
    case J_VEC:
        return json_collection(r, t, depth, out);
    case J_OPTION:
        if (json_word(r, "null")) {
            *out = ty_record(r->s, TY_RECORD, 1, 0, NULL);
            return true;
        }
        break;
    case J_ENUM: {
        tagged = json_peek(r) != '"';
        TyValue key;
        if (tagged && !json_take(r, '{'))
            return false;
        if (!json_string(r, &key))
            return false;
        while (tag < t->count && !json_name(t->variants[tag].name, key))
            ++tag;
        if (tag == t->count || tagged == (t->variants[tag].shape == J_UNIT))
            return false;
        if (tagged && !json_take(r, ':'))
            return false;
        break;
    }
    case J_STRUCT:
        break;
    default:
        return false;
    }
    const TyJsonVariant *v = &t->variants[tag];
    TyObject *o = ty_alloc(r->s, &r->s->heap, TY_RECORD, v->count);
    if (v->shape != J_UNIT && !json_payload(r, v, depth, o))
        return false;
    if (tagged && !json_take(r, '}'))
        return false;
    *out = (TyValue){tag, o};
    return true;
}

static TyValue json_result(TyIsolate *s, TyValue v, const char *error) {
    if (error)
        v = ty_text(s, (const uint8_t *)error, strlen(error));
    return ty_record(s, TY_RECORD, error != NULL, 1, &v);
}
TY_API TyValue ty_json_decode(TyIsolate *s, unsigned type, TyValue input) {
    JsonReader r = {s, input.obj->text, input.obj->text + input.obj->size};
    TyValue out = ty_num(0);
    bool ok = json_read(&r, type, 0, &out);
    json_ws(&r);
    return json_result(s, out, ok && r.p == r.end ? NULL : "invalid JSON or schema mismatch");
}

// Count before allocating. No temporary buffers survive a trap and large
// outputs do not require multiple simultaneous copies on the isolate heap.
typedef struct {
    TyIsolate *s;
    uint8_t *data;
    size_t n, capacity;
} JsonWriter;
static void json_write(JsonWriter *w, const void *data, size_t n) {
    if (n > w->capacity - w->n)
        ty_fail(w->s, "T009 HeapLimit");
    if (w->data && n)
        memcpy(w->data + w->n, data, n);
    w->n += n;
}
static void json_quote(JsonWriter *w, const uint8_t *p, size_t n, bool name) {
    if (!w->data)
        ty_debit(w->s, n);
    json_write(w, "\"", 1);
    size_t start = 0;
    for (size_t i = 0; i < n; ++i) {
        uint8_t c = p[i];
        if (c >= 32 && c != '"' && c != '\\')
            continue;
        json_write(w, p + start, i - start);
        const char *shorts = "\b\f\n\r\t";
        const char *short_form = name && c ? strchr(shorts, c) : NULL;
        if (short_form || c >= 32) {
            uint8_t escape[] = {'\\', short_form ? (uint8_t)"bfnrt"[short_form - shorts] : c};
            json_write(w, escape, 2);
        } else {
            const char *hex = "0123456789abcdef";
            char escape[] = {'\\', 'u', '0', '0', hex[c >> 4], hex[c & 15]};
            json_write(w, escape, 6);
        }
        start = i + 1;
    }
    json_write(w, p + start, n - start);
    json_write(w, "\"", 1);
}
static void json_key(JsonWriter *w, TyJsonText t) {
    json_quote(w, (const uint8_t *)t.p, t.n, true);
}

static bool json_float(JsonWriter *w, double x, bool single) {
    char buf[384];
    size_t n = ty_decimal(buf, x, single);
    if (!n) return false;
    json_write(w, buf, n);
    return true;
}
static bool json_emit(JsonWriter *w, unsigned type, TyValue v, unsigned depth) {
    if (depth > 48)
        ty_fail(w->s, "T009 HeapLimit");
    if (!w->data)
        ty_debit(w->s, 1);
    const TyJsonType *t = &ty_schema[type];
    TyObject *o = v.obj;
    switch (t->kind) {
    case J_STR:
        json_quote(w, o->text, o->size, false);
        return true;
    case J_BOOL:
        json_write(w, v.bits ? "true" : "false", v.bits ? 4 : 5);
        return true;
    case J_INT:
    case J_UINT: {
        char buf[32];
        int n = t->kind == J_INT ? snprintf(buf, sizeof buf, "%" PRId64, (int64_t)v.bits)
                                 : snprintf(buf, sizeof buf, "%" PRIu64, v.bits);
        if (n < 0 || n >= (int)sizeof buf)
            return false;
        json_write(w, buf, (size_t)n);
        return true;
    }
    case J_F32:
        return json_float(w, ty_f32(v), true);
    case J_F64:
        return json_float(w, ty_f64(v), false);
    case J_VEC:
    case J_MAP: {
        bool map = t->kind == J_MAP;
        json_write(w, map ? "{" : "[", 1);
        for (size_t i = 0; i < o->size; ++i) {
            if (i)
                json_write(w, ",", 1);
            if (map) {
                TyObject *key = o->fields.data[i++].obj;
                json_quote(w, key->text, key->size, false);
                json_write(w, ":", 1);
            }
            if (!json_emit(w, t->element, o->fields.data[i], depth + 1))
                return false;
        }
        json_write(w, map ? "}" : "]", 1);
        return true;
    }
    case J_OPTION:
        if (v.bits == 1) {
            json_write(w, "null", 4);
            return true;
        }
        break;
    case J_ENUM:
    case J_STRUCT:
        break;
    default:
        return false;
    }
    if (!o || v.bits >= t->count)
        return false;
    const TyJsonVariant *variant = &t->variants[v.bits];
    bool tagged = t->kind == J_ENUM, named = variant->shape == J_NAMED;
    bool tuple = variant->shape == J_TUPLE && variant->count != 1;
    if (tagged) {
        if (variant->shape == J_UNIT) {
            json_key(w, variant->name);
            return true;
        }
        json_write(w, "{", 1);
        json_key(w, variant->name);
        json_write(w, ":", 1);
    }
    if (named || tuple)
        json_write(w, named ? "{" : "[", 1);
    for (size_t i = 0; i < variant->count; ++i) {
        if (i)
            json_write(w, ",", 1);
        const TyJsonField *field = &variant->fields[i];
        if (named) {
            json_key(w, field->name);
            json_write(w, ":", 1);
        }
        if (!json_emit(w, field->type, o->fields.data[i], depth + 1))
            return false;
    }
    if (named || tuple)
        json_write(w, named ? "}" : "]", 1);
    if (tagged)
        json_write(w, "}", 1);
    return true;
}
TY_API TyValue ty_json_encode(TyIsolate *s, unsigned type, TyValue value) {
    JsonWriter w = {s, NULL, 0, 64u << 20};
    if (!json_emit(&w, type, value, 0))
        return json_result(s, ty_num(0), "unsupported JSON value");
    TyObject *o = ty_alloc(s, &s->heap, TY_TEXT, w.n);
    w.capacity = w.n;
    w.n = 0;
    w.data = o->text;
    if (!json_emit(&w, type, value, 0) || w.n != w.capacity)
        return json_result(s, ty_num(0), "unsupported JSON value");
    return json_result(s, (TyValue){0, o}, NULL);
}
