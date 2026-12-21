// Keys encode the direction in bit 21. The data contains UTF-8 expansions.
static size_t ty_case_pass(TyIsolate *s, TyObject *o, bool upper, unsigned char *out) {
    size_t len = 0;
    for (size_t i = 0; i < o->size;) {
        uint32_t scalar;
        unsigned width = ty_decode(o->text + i, o->size - i, &scalar);
        if (!width) ty_fail(s, "T012 Bounds");
        uint32_t key = scalar | ((uint32_t)upper << 21);
        size_t begin = 0, end = sizeof ty_cases / sizeof *ty_cases;
        const unsigned char *data = o->text + i;
        size_t n = width;
        while (begin < end) {
            size_t mid = begin + (end - begin) / 2;
            if (ty_cases[mid].key < key) begin = mid + 1;
            else if (ty_cases[mid].key > key) end = mid;
            else {
                data = ty_case_bytes + ty_cases[mid].start;
                n = ty_cases[mid].len;
                break;
            }
        }
        if (n > SIZE_MAX - len) ty_fail(s, "T009 HeapLimit");
        if (out) memcpy(out + len, data, n);
        len += n;
        i += width;
    }
    return len;
}
TY_API TyValue ty_case(TyIsolate *s, TyObject *o, bool upper) {
    size_t len = ty_case_pass(s, o, upper, NULL);
    TyObject *out = ty_alloc(s, &s->heap, TY_TEXT, len);
    ty_case_pass(s, o, upper, out->text);
    return (TyValue){0, out};
}
