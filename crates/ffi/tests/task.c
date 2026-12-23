#include "tyle.h"
#include <assert.h>
#include <string.h>

static size_t ids[3], cancelled[3], starts, stops;
static size_t cleanups;
static int32_t cleanup(uint64_t user,const TyleValue *args,size_t n,TyleValue *out) {
    (void)user;
    (void)args;
    assert(n==0);
    *out=(TyleValue){0};
    cleanups++;
    return 0;
}
static int32_t start(uint64_t user, size_t id, const TyleValue *args, size_t n) {
    assert(user==7 && id && n==1 && args[0].tag==TYLE_I64);
    size_t i=(size_t)args[0].bits;
    assert(i<3);
    ids[i]=id;
    starts++;
    return 0;
}
static void stop(uint64_t user, size_t id) {
    assert(user==7 && id);
    stops++;
    for (size_t i=0; i<3; ++i)
        if(ids[i]==id){cancelled[i]++;return;}
    assert(0);
}
#define BEGIN(name) tyle_begin(vm,name,sizeof(name)-1,NULL,0,500,&err)
#define RUN() tyle_resume(vm,100,&out,&err)
int main(void){
    const char src[]=
        "#[suspend] import fn read(n:i64)->str;"
        "pub fn exchange()->i64{let n:i64=yield;n}"
        "pub fn race()->str{yield 7; select {a=read(1)=>a,b=read(2)=>b+\"!\"}}"
        "import fn cleanup();"
        "pub fn wait()->str{defer cleanup();read(0)}"
        "pub fn spin()->i64{while true{} 1}";
    Tyle *vm=NULL;
    TyleError err={0};
    TyleValue out={0};
    assert(!tyle_compile(src,sizeof(src)-1,32,1<<20,&vm,&err));
    const uint32_t args[]={TYLE_I64};
    assert(!tyle_grant_suspend(vm,"read",4,args,1,TYLE_STR,2,start,stop,7,&err));
    assert(!tyle_grant(vm,"cleanup",7,NULL,0,TYLE_VOID,0,cleanup,0,&err));
    assert(tyle_call(vm,"wait",4,NULL,0,500,&out,&err)==TYLE_TRAP);
    assert(!strcmp(err.message,"WouldBlock") && !starts);
    size_t initial=cleanups;
    assert(!BEGIN("exchange"));
    assert(RUN()==TYLE_TRAP && !strcmp(err.message,"WouldBlock"));
    assert(!BEGIN("race"));
    assert(!tyle_cancel(vm,&err) && !starts);
    assert(!BEGIN("race"));
    assert(BEGIN("wait")==TYLE_INVALID);
    assert(tyle_call(vm,"wait",4,NULL,0,500,&out,&err)==TYLE_INVALID);
    assert(tyle_resume(vm,0,&out,&err)==TYLE_PAUSED);
    assert(RUN()==TYLE_YIELDED && out.tag==TYLE_I64 && out.bits==7);
    while(tyle_resume(vm,1,&out,&err)==TYLE_PAUSED){}
    assert(RUN()==TYLE_WAITING && starts==2 && ids[1]!=ids[2]);
    uint8_t text[]={'o','k'};
    TyleValue reply={TYLE_STR,0,text,2};
    assert(!tyle_complete(vm,ids[2],&reply,&err));
    text[0]='x';
    assert(cancelled[1]==1 && !cancelled[2]);
    assert(tyle_complete(vm,ids[1],&reply,&err)==TYLE_INVALID);
    assert(RUN()==TYLE_OK && out.len==3 && !memcmp(out.data,"ok!",3));
    assert(RUN()==TYLE_INVALID);
    assert(!BEGIN("wait"));
    assert(RUN()==TYLE_WAITING);
    size_t stale=ids[0];
    assert(!tyle_cancel(vm,&err) && cancelled[0]==1 && cleanups==initial+1);
    assert(!BEGIN("wait"));
    assert(RUN()==TYLE_WAITING && stale!=ids[0]);
    assert(tyle_complete(vm,stale,&reply,&err)==TYLE_INVALID);
    assert(tyle_complete(vm,ids[0],NULL,&err)==TYLE_TRAP);
    assert(!strcmp(err.message,"HostError") && err.end>err.start);
    assert(!BEGIN("wait"));
    assert(RUN()==TYLE_WAITING);
    reply.tag=TYLE_I64;
    assert(tyle_complete(vm,ids[0],&reply,&err)==TYLE_TRAP);
    assert(!strcmp(err.message,"SignatureMismatch"));
    assert(!BEGIN("spin"));
    assert(RUN()==TYLE_PAUSED);
    int status;
    do {status=RUN();} while(status==TYLE_PAUSED);
    assert(status==TYLE_TRAP && !strcmp(err.message,"OutOfFuel"));
    assert(!BEGIN("wait"));
    assert(RUN()==TYLE_WAITING);
    tyle_free(vm);
    assert(stops==3 && cancelled[0]==2 && cleanups==initial+4);
}
