#include "Luau/Compiler.h"
#include "Luau/CodeGen.h"
#include "lua.h"
#include "lualib.h"
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iterator>
#include <string>
using Clock = std::chrono::steady_clock;
long long elapsed(Clock::time_point start) {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now()-start).count();
}

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    std::string name=argv[1];
    std::ifstream input("workloads/"+name+".luau");
    std::string src((std::istreambuf_iterator<char>(input)), {});
    double n=std::atof(argv[2]);
    bool affine=name=="affine";
    Luau::CompileOptions options;
    options.optimizationLevel=2;
    options.typeInfoLevel=1;
    for(int i=0;i<31;i++){
        auto start=Clock::now();
        lua_State* L=luaL_newstate();
#ifdef NATIVE
        if(!Luau::CodeGen::isSupported()) return 2;
        Luau::CodeGen::create(L);
#endif
        auto bc=Luau::compile(src,options);
        if(luau_load(L,"bench",bc.data(),bc.size(),0)) return 3;
        if(lua_pcall(L,0,1,0) || !lua_isfunction(L,-1)) return 4;
        auto frontend=elapsed(start);
        size_t bytes=bc.size();
#ifdef NATIVE
        Luau::CodeGen::CompilationStats stats;
        auto result=Luau::CodeGen::compile(L,-1,0,&stats);
        if(result.hasErrors() || stats.functionsBound!=1 || !Luau::CodeGen::isNativeExecutionEnabled(L)){
            std::fprintf(stderr,"native error %d, compiled %u, bound %u\n",int(result.result),stats.functionsCompiled,stats.functionsBound);
            return 5;
        }
        bytes=stats.nativeCodeSizeBytes;
#endif
        auto total=elapsed(start);
        auto call=[&](){
            lua_pushvalue(L,-1);
            lua_pushnumber(L,n);
            lua_pushnumber(L,affine?0.25:13);
            lua_pushnumber(L,affine?0.999999:(name=="sum"?1:127));
            if(lua_pcall(L,3,1,0) || !lua_isnumber(L,-1)) std::abort();
            double value=lua_tonumber(L,-1);
            lua_pop(L,1);
            return value;
        };
        auto t=Clock::now();
        double answer=call();
        auto first=elapsed(t);
        t=Clock::now();
        for(int j=0;j<5;j++) if(call()!=answer) std::abort();
        auto warm=elapsed(t)/5;
        std::printf("%lld,%lld,%lld,%lld,%zu,%.17f\n",frontend,total,first,warm,bytes,answer);
        lua_close(L);
    }
}
