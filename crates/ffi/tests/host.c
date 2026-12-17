#include "tyle.h"
#include <assert.h>
#include <string.h>
#define CALL(name) tyle_call(vm, name, sizeof(name)-1, &arg, 1, 1000, &out, &err)

static int32_t echo(uint64_t user, const TyleValue *args, size_t count,
                    TyleValue *result) {
    assert(count == 1 && args[0].tag == TYLE_STR);
    if (user == 1) return 1;
    if (user == 2) {
        result->tag = TYLE_I64;
        return 0;
    }
    *result = args[0];
    return 0;
}

int main(void) {
    TyleError err = {0};
    Tyle *vm = NULL;
    TyleValue out = {0}, arg = {0};
    tyle_free(NULL);
    assert(tyle_compile(NULL, 1, 8, 4096, &vm, NULL) == TYLE_INVALID);
    assert(tyle_compile("\xff", 1, 8, 4096, &vm, &err) == TYLE_COMPILE_ERROR);
    assert(!vm && err.start == 0 && err.end == 1 && !strncmp(err.message, "E001", 4));
    const char src[] =
        "import fn echo(x:str)->str;"
        "pub fn text(x:str)->str{echo(x)} pub fn raw(x:bytes)->bytes{x}"
        "pub fn number(x:f64)->f64{x} pub fn single(x:f32)->f32{x}"
        "fn hidden(x:i64)->i64{x} pub fn kind(x:type)->type{x} pub fn empty(){}"
        "pub fn divide(x:i64)->i64{1/x} pub fn flag(x:bool)->bool{x}";
    assert(tyle_compile(src, sizeof(src)-1, SIZE_MAX, 4096, &vm, &err) != 0);
    assert(tyle_compile(src, sizeof(src)-1, 8, 4096, &vm, &err) == 0);
    const uint8_t data[] = {'a',0,0xc3,0xa9};
    const uint32_t params[] = {TYLE_STR};
    arg = (TyleValue){TYLE_STR, 0, data, sizeof(data)};
    for (int user = 2; user >= 0; --user) {
        assert(!tyle_grant(vm,"echo",4,params,1,TYLE_STR,1,echo,user,&err));
        if (user) {
            assert(CALL("text") == TYLE_TRAP);
            assert(!strcmp(err.message, user == 2 ? "SignatureMismatch" : "HostError"));
        } else {
            assert(!CALL("text"));
            assert(out.tag == TYLE_STR && out.len == sizeof(data));
            assert(!memcmp(out.data, data, out.len));
        }
    }
    arg.len--;
    assert(CALL("text") == TYLE_TRAP && !strcmp(err.message, "Decode"));
    arg.tag = TYLE_BYTES;
    assert(!CALL("raw") && out.len == arg.len && !memcmp(out.data, data, arg.len));
    arg = (TyleValue){.tag=TYLE_TYPE, .bits=TYLE_I64};
    assert(!CALL("kind") && out.tag == TYLE_TYPE && out.bits == TYLE_I64);
    arg = (TyleValue){.tag=TYLE_F64, .bits=UINT64_C(0x7ff8000000000001)};
    assert(!CALL("number") && out.bits == arg.bits);
    arg = (TyleValue){.tag=TYLE_F32, .bits=0x80000000};
    assert(!CALL("single") && out.bits == arg.bits);
    arg = (TyleValue){.tag=TYLE_BOOL, .bits=2};
    assert(CALL("flag") == TYLE_TRAP);
    arg = (TyleValue){.tag=TYLE_I64};
    assert(CALL("hidden") == TYLE_TRAP && !strcmp(err.message, "PermissionDenied"));
    assert(CALL("divide") == TYLE_TRAP && !strcmp(err.message, "DivisionByZero"));
    assert(err.end > err.start);
    assert(!tyle_call(vm, "empty", 5, NULL, 0, 100, &out, &err));
    assert(out.tag == TYLE_VOID);
    tyle_free(vm);
    return 0;
}
