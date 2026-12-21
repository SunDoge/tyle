// Options use the same tag and field layout as ordinary Tyle constructors.
static TyValue ty_option(TyIsolate *s, const TyValue *item) {
    return ty_record(s, TY_RECORD, !item, item != NULL, item);
}
TY_API TyValue ty_end(TyIsolate *s, TyObject *o, bool last) {
    if (!o->size) return ty_option(s, NULL);
    size_t i = last ? o->size - 1 : 0;
    TyValue v = o->kind == TY_TEXT ? ty_num(o->text[i]) : o->fields.data[i];
    return ty_option(s, &v);
}
TY_API TyValue ty_entry(TyIsolate *s, TyObject *o, TyValue key) {
    size_t i = ty_find(o, key);
    return ty_option(s, i == SIZE_MAX ? NULL : o->fields.data + i + 1);
}
// A non-null item inserts into a vector. Removal preserves map iteration order.
TY_API TyValue ty_edit(TyIsolate *s, TyValue v, TyValue key, const TyValue *item) {
    TyObject *o = v.obj;
    size_t pos, skip;
    if (o->kind == TY_MAP) {
        pos = ty_find(o, key);
        if (pos == SIZE_MAX) return v;
        skip = 2;
    } else {
        if (key.bits > o->size || (!item && key.bits == o->size))
            ty_fail(s, "T012 Bounds");
        pos = (size_t)key.bits;
        skip = !item;
    }
    TyObject *out = ty_alloc(s, &s->heap, o->kind, o->size - skip + (item != NULL));
    for (size_t i = 0; i < pos; ++i) ty_append(s, out, o->fields.data[i]);
    if (item) ty_append(s, out, *item);
    for (size_t i = pos + skip; i < o->size; ++i) ty_append(s, out, o->fields.data[i]);
    if (out->kind == TY_MAP) ty_index(s, out);
    return (TyValue){0, out};
}
TY_API TyValue ty_contains(TyIsolate *s, TyObject *o, TyValue v, unsigned mode) {
    for (size_t i = 0; i < o->size; ++i) {
        TyValue x = o->fields.data[i];
        if (x.obj) ty_debit(s, x.obj->size);
        if (mode == 32 ? ty_f32(x) == ty_f32(v) :
            mode == 64 ? ty_f64(x) == ty_f64(v) : ty_equal(&x, &v))
            return ty_num(1);
    }
    return ty_num(0);
}
// Offsets remain 64-bit until checked, including on 32-bit targets.
static size_t ty_byte_offset(TyIsolate *s, TyObject *o, uint64_t at, unsigned n) {
    if (n > o->size || at > o->size - n) ty_fail(s, "T012 Bounds");
    return (size_t)at;
}
TY_API uint64_t ty_read_bytes(TyIsolate *s, TyObject *o, uint64_t at, unsigned n, bool le) {
    size_t start = ty_byte_offset(s, o, at, n);
    uint64_t bits = 0;
    for (unsigned i = 0; i < n; ++i)
        bits |= (uint64_t)o->text[start + (le ? i : n - 1 - i)] << (8*i);
    return bits;
}
TY_API TyValue ty_write_bytes(TyIsolate *s, TyObject *o, uint64_t at, unsigned n, bool le,
                              uint64_t bits) {
    size_t start = ty_byte_offset(s, o, at, n);
    TyValue out = ty_text(s, o->text, o->size);
    for (unsigned i = 0; i < n; ++i)
        out.obj->text[start + (le ? i : n - 1 - i)] = (unsigned char)(bits >> (8*i));
    return out;
}
TY_API bool ty_affix(TyObject *o, TyObject *pat, bool suffix) {
    return pat->size <= o->size &&
           !memcmp(o->text + (suffix ? o->size - pat->size : 0), pat->text, pat->size);
}
// Both inputs are bounded by the heap limit. Charge for worst-case comparisons
// before scanning and never treat embedded zeroes as terminators.
static size_t ty_next(TyObject *o, TyObject *pat, size_t start) {
    if (pat->size <= o->size)
        for (size_t i = start; i <= o->size - pat->size; ++i)
            if (!memcmp(o->text + i, pat->text, pat->size)) return i;
    return SIZE_MAX;
}
TY_API uint64_t ty_search(TyIsolate *s, TyObject *o, TyObject *pat) {
    ty_debit(s, (uint64_t)o->size * pat->size);
    size_t i = ty_next(o, pat, 0);
    return i == SIZE_MAX ? UINT64_MAX : (uint64_t)i;
}
TY_API TyValue ty_split_replace(TyIsolate *s, TyObject *o, TyObject *pat, TyObject *replacement) {
    if (!pat->size) ty_fail(s, "T012 Bounds");
    ty_debit(s, (uint64_t)o->size * pat->size);
    size_t count = 0, end;
    for (size_t at = 0; (end = ty_next(o, pat, at)) != SIZE_MAX; at = end + pat->size)
        ++count;
    uint64_t n = count + 1;
    if (replacement) {
        uint64_t extra = (uint64_t)count * replacement->size;
        ty_debit(s, extra);
        n = o->size - count * pat->size + extra;
        if (n > SIZE_MAX) ty_fail(s, "T009 HeapLimit");
    }
    TyObject *out = ty_alloc(s, &s->heap, replacement ? TY_TEXT : TY_VEC, (size_t)n);
    size_t pos = 0, at = 0;
    for (size_t i = 0; i <= count; ++i) {
        end = i == count ? o->size : ty_next(o, pat, at);
        if (replacement) {
            memcpy(out->text + pos, o->text + at, end - at);
            pos += end - at;
            if (i < count) {
                memcpy(out->text + pos, replacement->text, replacement->size);
                pos += replacement->size;
            }
        } else {
            ty_append(s, out, ty_text(s, o->text + at, end - at));
        }
        at = end + pat->size;
    }
    return (TyValue){0, out};
}
// Search for the fewest significant digits that round-trip, then expand
// scientific notation to match the VM's decimal Display representation.
TY_API size_t ty_decimal(char out[384], double x, bool single) {
    size_t len = 0;
    if (!isfinite(x))
        return 0;
    if (signbit(x)) {
        out[len++] = '-';
        x = -x;
    }
    if (x == 0) {
        out[len++] = '0';
        return len;
    }
    char buf[64];
    for (int precision = 0; precision <= (single ? 8 : 16); ++precision) {
        int n = snprintf(buf, sizeof buf, "%.*e", precision, x);
        if (n < 0 || n >= (int)sizeof buf)
            return 0;
        double y = strtod(buf, NULL);
        if (single ? (float)y == (float)x : y == x)
            break;
    }
    char *exp = strrchr(buf, 'e');
    if (!exp)
        return 0;
    int dot = atoi(exp + 1) + 1;
    // Even the smallest positive subnormal needs at most 324 fractional places.
    if (dot < -323 || dot > 309) return 0;
    int digits = 0;
    for (char *p = buf; p < exp; ++p)
        if (*p >= '0' && *p <= '9')
            buf[digits++] = *p;
    while (digits > 1 && buf[digits - 1] == '0')
        --digits;
    if (dot <= 0)
        out[len++] = '0';
    for (int i = dot < 0 ? dot : 0; i < digits || i < dot; ++i) {
        if (i == dot)
            out[len++] = '.';
        out[len++] = i >= 0 && i < digits ? buf[i] : '0';
    }
    return len;
}
TY_API TyValue ty_format_float(TyIsolate *s, double x, bool single, int digits) {
    char buf[384];
    const char *text = buf;
    size_t n;
    if (!isfinite(x)) {
        text = isnan(x) ? "NaN" : signbit(x) ? "-inf" : "inf";
        n = strlen(text);
    } else if (digits < 0) {
        n = ty_decimal(buf, x, single);
        if (!n) ty_fail(s, "T009 HeapLimit");
    } else {
        int written = snprintf(buf, sizeof buf, "%.*f", digits, x);
        if (written < 0 || written >= (int)sizeof buf) ty_fail(s, "T009 HeapLimit");
        n = (size_t)written;
        // The host's decimal separator may contain more than one byte.
        if (digits) {
            size_t dot = strspn(buf, "-0123456789");
            if (dot + digits >= n) ty_fail(s, "T009 HeapLimit");
            memmove(buf + dot + 1, buf + n - digits, digits);
            buf[dot] = '.';
            n = dot + 1 + digits;
        }
    }
    ty_debit(s, n);
    return ty_text(s, (const unsigned char *)text, n);
}
TY_API TyValue ty_quote(TyIsolate *s, TyObject *o) {
    size_t n = 2;
    for (size_t i = 0; i < o->size; ++i) {
        unsigned c = o->text[i];
        n += c < 32 ? 6 : c == '"' || c == '\\' ? 2 : 1;
    }
    ty_debit(s, n);
    TyObject *out = ty_alloc(s, &s->heap, TY_TEXT, n);
    unsigned char *p = out->text;
    *p++ = '"';
    for (size_t i = 0; i < o->size; ++i) {
        unsigned char c = o->text[i];
        if (c < 32) {
            const char *hex = "0123456789abcdef";
            memcpy(p, "\\u00", 4);
            p += 4;
            *p++ = hex[c >> 4];
            *p++ = hex[c & 15];
        } else {
            if (c == '"' || c == '\\') *p++ = '\\';
            *p++ = c;
        }
    }
    *p = '"';
    return (TyValue){0, out};
}
// A vector returned by Cell.get() remains an immutable snapshot.
TY_API TyValue ty_cell_edit(TyIsolate *s, TyObject *cell, TyValue value, bool remove) {
    TyValue old = cell->fields.data[0];
    ty_debit(s, old.obj->size);
    for (size_t i = 0; i < old.obj->size; ++i) {
        if (old.obj->fields.data[i].bits != value.bits) continue;
        if (remove)
            cell->fields.data[0] = ty_edit(s, old, ty_num(i), NULL);
        return ty_num(remove);
    }
    if (!remove)
        cell->fields.data[0] = ty_update(s, old, ty_num(0), value);
    return ty_num(!remove);
}
