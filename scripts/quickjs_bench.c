// Embedded QuickJS counterpart to crates/wasm/examples/register.rs.
#include <assert.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>
#include <time.h>
#include "quickjs.h"

static uint64_t now(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static JSValue inc(JSContext *ctx, JSValueConst self, int argc, JSValueConst *args) {
    int32_t x;
    if (argc != 1 || JS_ToInt32(ctx, &x, args[0]) < 0 || x == INT32_MAX)
        return JS_ThrowRangeError(ctx, "bad input");
    return JS_NewInt32(ctx, x + 1);
}

struct provider { JSValue key, info; };

static JSValue get_provider(JSContext *ctx, JSValueConst self, int argc, JSValueConst *args) {
    struct provider *p = JS_GetContextOpaque(ctx);
    if (argc != 1 || !JS_StrictEq(ctx, args[0], p->key)) return JS_UNDEFINED;
    return JS_DupValue(ctx, p->info);
}

static const struct workload {
    const char *name, *source;
    int expected, boolean, alternate;
} cases[] = {
    {"layout_arg","function panel(visible,body){if(visible)return body();return 0} function row(body){return body()} "
    "function main(width){const compact=panel(width<640,()=>row(()=>width-16));"
    "const wide=panel(639<width,()=>row(()=>(width-48)/2));return compact+wide}",304,0,576},
    {"path_arg","function main(root){const path=root+'/lib'+'/user.tyl';return path==='out/lib/user.tyl'}",1,1},
    {"map_arg","function main(key){const m=new Map();m.set('one',1);m.set('two',2);return m.get(key)}",2,0},
    {"short", "function main(){return 42}", 42, 0},
    {"path", "function main(){const root='out';const path=root+'/lib'+'/user.tyl';"
             "return path==='out/lib/user.tyl'}", 1, 1},
    {"provider", "function main(){const info=getProvider('CppInfo');"
                 "return info!==undefined && info.include==='include'}", 1, 1},
    {"host", "function main(){return inc(41)}", 42, 0},
    {"loop", "function main(){let i=0,sum=0;while(i<10){sum=sum+i;i=i+1}return sum}", 45, 0},
    {"float1000", "function main(){let i=0.25,sum=0.125;while(i<1000){sum=sum+i;i=i+1}return sum===499750.125}", 1, 1},
    {"pipeline","function main(){let i=0,sum=0;while(i<1000){if(i<500)sum=sum+i*i;i++}return sum}",41541750,0},
    {"range1000","function main(){let i=0,sum=0;while(i<1000){sum=sum+i;i++}return sum}",499500,0},
    {"loop1000", "function main(){let i=0,sum=0;while(i<1000){sum=sum+i;i=i+1}return sum}", 499500, 0},
    {"map", "function main(){const m=new Map();m.set('one',1);m.set('two',2);"
            "return m.get('two')}", 2, 0},
};

static void call(JSContext *ctx, JSValue fn, const struct workload *w, JSValue *inputs, int i) {
    JSValue r = JS_Call(ctx, fn, JS_UNDEFINED, inputs!=NULL, inputs?&inputs[i%2]:NULL);
    int expected=inputs && i%2?(w->alternate?w->alternate:w->expected-1):w->expected;
    if (w->boolean) {
        assert(JS_IsBool(r) && JS_ToBool(ctx, r) == expected);
    } else {
        int32_t result;
        assert(JS_IsNumber(r) && JS_ToInt32(ctx, &result, r) == 0 && result == expected);
    }
    JS_FreeValue(ctx, r);
}

int main(int argc, char **argv) {
    uint64_t start = now();
    assert(argc == 3);
    const struct workload *w = NULL;
    for (size_t i = 0; i < sizeof cases / sizeof *cases; ++i)
        if (!strcmp(argv[1], cases[i].name)) w = &cases[i];
    assert(w);
    int cached = !strcmp(argv[2], "cached");
    JSRuntime *rt = JS_NewRuntime();
    assert(rt);
    JS_SetMemoryLimit(rt, 4 * 1024 * 1024);
    JSContext *ctx = JS_NewContext(rt);
    assert(ctx);
    JSValue global = JS_GetGlobalObject(ctx);
    if (!strcmp(w->name, "host"))
        JS_SetPropertyStr(ctx, global, "inc", JS_NewCFunction(ctx, inc, "inc", 1));
    struct provider p = {JS_UNDEFINED, JS_UNDEFINED};
    if (!strcmp(w->name, "provider")) {
        JSValue info = JS_NewObject(ctx);
        JS_SetPropertyStr(ctx, info, "include", JS_NewString(ctx, "include"));
        p.key = JS_NewString(ctx, "CppInfo");
        p.info = info;
        JS_SetContextOpaque(ctx, &p);
        JS_SetPropertyStr(ctx, global, "getProvider", JS_NewCFunction(ctx, get_provider, "getProvider", 1));
    }
    JSValue script = JS_Eval(ctx, w->source, strlen(w->source), "case.js", JS_EVAL_TYPE_GLOBAL);
    assert(!JS_IsException(script));
    JS_FreeValue(ctx, script);
    JSValue fn = JS_GetPropertyStr(ctx, global, "main");
    JSValue pair[2], *inputs=NULL;
    if (w->alternate) {
        pair[0]=JS_NewInt32(ctx,320); pair[1]=JS_NewInt32(ctx,1200);inputs=pair;
    } else if (strstr(w->name,"_arg")) {
        pair[0]=JS_NewString(ctx,w->boolean?"out":"two");
        pair[1]=JS_NewString(ctx,w->boolean?"obj":"one");
        inputs=pair;
    }
    call(ctx, fn, w,inputs,0);
    uint64_t first = now() - start;
    start = now();
    const int rounds = 2000;
    for (int i = 0; i < rounds; ++i) {
        JSValue entry = cached ? fn : JS_GetPropertyStr(ctx, global, "main");
        call(ctx, entry, w,inputs,i);
        if (!cached) JS_FreeValue(ctx, entry);
    }
    printf("%" PRIu64 " %" PRIu64 "\n", first, (now() - start) / rounds);
    if(inputs){JS_FreeValue(ctx,pair[0]); JS_FreeValue(ctx,pair[1]);}
    JS_FreeValue(ctx, p.key);
    JS_FreeValue(ctx, p.info);
    JS_FreeValue(ctx, fn);
    JS_FreeValue(ctx, global);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);
    return 0;
}
