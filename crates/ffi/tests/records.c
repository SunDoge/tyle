#include "tyle.h"
#include <assert.h>
#include <string.h>

static const char src[] =
    "struct Node { items: Vec<Node> }"
    "pub fn tree(n:Node)->Node {n}"
    "pub fn intern(a:atom)->atom {a}"
    "struct Item { name: str, id: u64 }"
    "enum Change { Reset, Set(Item) }"
    "struct Batch { edits: Vec<Change>, flags: Map<str,bool>, pair: Array<i64,2> }"
    "import fn accept(b:Batch)->Batch;"
    "pub fn send(b:Batch)->Batch { accept(b) }"
    "pub fn first(b:Batch)->Change { b.edits[0] }"
    "pub fn valid(b:Batch)->bool { b.flags[\"ok\"] && b.pair[1]==22 }"
    "pub fn echo(t:type)->type {t}"
    "pub fn cell(c:Cell<i64>)->i64{c.get()}";

static uint32_t get_tag(Tyle *vm, const char *name) {
    uint32_t tag=0;
    assert(tyle_type(vm,name,strlen(name),&tag,NULL)==TYLE_OK);
    return tag;
}

static const TyleValue *fields(TyleValue value) {
    return (const TyleValue *)value.data;
}
static int32_t accept(uint64_t user, const TyleValue *args, size_t n, TyleValue *out) {
    assert(n==1 && args[0].tag==user && args[0].len==3);
    TyleValue edit=fields(fields(args[0])[0])[0];
    assert(edit.bits==1 && edit.len==1);
    assert(fields(fields(edit)[0])[1].bits==UINT64_MAX);
    *out=args[0];
    return 0;
}

#define RECORD(t,b,x) (TyleValue){t,b,(const uint8_t *)(x),sizeof(x)/sizeof((x)[0])}
#define CALL(f) tyle_call(vm,f,sizeof(f)-1,&arg,1,10000,&out,&err)

int main(void) {
    Tyle *vm=NULL, *other=NULL;
    TyleError err={0};
    TyleValue out={0};
    assert(!tyle_compile(src,sizeof(src)-1,16,1<<20,&vm,&err));
    assert(!tyle_compile(src,sizeof(src)-1,16,1<<20,&other,&err));
    uint32_t batch=get_tag(vm,"Batch"), item=get_tag(vm,"Item"), change=get_tag(vm,"Change");
    uint32_t edits=get_tag(vm,"Vec<Change>"), map=get_tag(vm,"Map<str,bool>"), pair=get_tag(vm,"Array<i64,2>");
    assert(batch==get_tag(vm,"Batch") && batch!=get_tag(other,"Batch"));
    uint32_t unknown;
    assert(tyle_type(vm,"Cell<i64>",9,&unknown,&err)!=TYLE_OK);
    assert(tyle_type(vm,"No",2,&unknown,&err)!=TYLE_OK);
    assert(!tyle_grant(vm,"accept",6,&batch,1,batch,1,accept,batch,&err));
    TyleValue props[]={{TYLE_STR,0,(const uint8_t *)"a\0b",3},{TYLE_U64,UINT64_MAX,NULL,0}};
    TyleValue payload[]={RECORD(item,0,props)};
    TyleValue changes[]={RECORD(change,1,payload),{change,0,NULL,0}};
    TyleValue flags[]={{TYLE_STR,0,(const uint8_t *)"ok",2},{TYLE_BOOL,1,NULL,0},
                       {TYLE_STR,0,(const uint8_t *)"no",2},{TYLE_BOOL,0,NULL,0}};
    TyleValue nums[]={{TYLE_I64,20,NULL,0},{TYLE_I64,22,NULL,0}};
    TyleValue input[]={RECORD(edits,0,changes),RECORD(map,0,flags),RECORD(pair,0,nums)};
    TyleValue arg=RECORD(batch,0,input);
    assert(!CALL("valid") && out.bits==1);
    assert(!CALL("send") && out.tag==batch && out.len==3);
    TyleValue text=fields(fields(fields(fields(out)[0])[0])[0])[0];
    assert(text.len==3 && !memcmp(text.data,"a\0b",3));
    assert(fields(out)[1].len==4 && fields(out)[2].tag==pair);
    assert(!CALL("first") && out.tag==change && out.bits==1);
    changes[0].bits=9;
    assert(CALL("send")==TYLE_TRAP);
    changes[0].bits=1;
    flags[2].data=flags[0].data;
    assert(CALL("send")==TYLE_TRAP);
    flags[2].data=(const uint8_t *)"no";
    props[1].tag=TYLE_I64;
    assert(CALL("send")==TYLE_TRAP);
    props[1].tag=TYLE_U64;
    input[0].len=SIZE_MAX;
    assert(CALL("send")==TYLE_TRAP);
    input[0].len=2;
    assert(!CALL("send"));
    arg.tag=get_tag(other,"Batch");
    assert(CALL("send")==TYLE_TRAP);
    arg=(TyleValue){TYLE_TYPE,batch,NULL,0};
    assert(!CALL("echo") && out.bits==batch);
    TyleValue node={get_tag(vm,"Node"),0,NULL,1};
    TyleValue children={get_tag(vm,"Vec<Node>"),0,(const uint8_t *)&node,1};
    node.data=(const uint8_t *)&children;
    arg=node;
    assert(CALL("tree")==TYLE_TRAP && !strcmp(err.message,"HeapLimit"));
    children.len=0;
    assert(!CALL("tree") && fields(out)[0].len==0);
    arg=(TyleValue){TYLE_ATOM,0,(const uint8_t *)"key",3};
    assert(!CALL("intern") && out.tag==TYLE_ATOM && !memcmp(out.data,"key",3));
    tyle_free(vm);
    tyle_free(other);
}
