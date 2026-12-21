// Per-module JSON metadata. Names and defaults can contain embedded NULs.
typedef struct {
    const char *p;
    size_t n;
} TyJsonText;
typedef struct {
    TyJsonText name;
    unsigned type;
    bool scalar;
    uint64_t bits;
    TyJsonText text;
} TyJsonField;
typedef struct {
    TyJsonText name;
    enum { J_UNIT, J_TUPLE, J_NAMED } shape;
    size_t count;
    const TyJsonField *fields;
} TyJsonVariant;
typedef struct {
    enum {
        J_UNSUPPORTED,
        J_INT,
        J_UINT,
        J_F32,
        J_F64,
        J_BOOL,
        J_STR,
        J_OPTION,
        J_VEC,
        J_MAP,
        J_STRUCT,
        J_ENUM
    } kind;
    uint64_t limit;
    unsigned element;
    size_t count;
    const TyJsonVariant *variants;
} TyJsonType;
