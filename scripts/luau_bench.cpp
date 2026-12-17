// Embedded interpreter, stock optimizer, no native code generation.
#include "lua.h"
#include "lualib.h"
#include "luacode.h"
#include <cassert>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>

struct Case {
    const char *name, *source;
    int expected;
    bool boolean;
    int alternate=0;
};
static const Case cases[] = {
    {"layout_arg","local function panel(visible,body) if visible then return body() end return 0 end "
     "local function row(body) return body() end "
     "function main(width) local compact=panel(width<640,function() return row(function() return width-16 end) end) "
     "local wide=panel(639<width,function() return row(function() return (width-48)/2 end) end) return compact+wide end",304,false,576},
    {"path_arg","function main(root) local path=root..'/lib'..'/user.tyl' return path=='out/lib/user.tyl' end",1,true},
    {"map_arg","function main(key) local m={} m.one=1 m.two=2 return m[key] end",2,false},
    {"fib","local function fib(i) if i<2 then return i end return fib(i-1)+fib(i-2) end function main() return fib(12) end",144,false},
    {"array_get_arg","function main(i) local a={i,20,30,40,50,60} return a[i+1] end",0,false,60},
    {"array_arg","function main(w) local a={w,1,2,3,4,5} return a[1]+a[6] end",325,false,1205},
    {"branch","function main() local i,sum=0,0 while i<1000 do if i<500 then sum=sum+i else sum=sum-i end i=i+1 end return sum end",-250000,false},
    {"blend","function main() local i,sum=0,0 while i<1000 do sum=sum*0.5+i i=i+1 end return sum end",1996,false},
    {"i8_loop","function main() local i,sum=0,0 while i<100 do sum=sum+1 i=i+1 end return sum end",100,false},
    {"u8_loop","function main() local i,sum=0,0 while i<100 do sum=sum+1 i=i+1 end return sum end",100,false},
    {"i16_loop","function main() local i,sum=0,0 while i<200 do sum=sum+i i=i+1 end return sum end",19900,false},
    {"u16_loop","function main() local i,sum=0,0 while i<200 do sum=sum+i i=i+1 end return sum end",19900,false},
    {"i32_loop","function main() local i,sum=0,0 while i<1000 do sum=sum+i i=i+1 end return sum end",499500,false},
    {"u32_loop","function main() local i,sum=0,0 while i<1000 do sum=sum+i i=i+1 end return sum end",499500,false},
    {"u64_loop","function main() local i,sum=0,0 while i<1000 do sum=sum+i i=i+1 end return sum end",499500,false},
    {"f32_loop","function main() local i,sum=0,0 while i<1000 do sum=sum+i i=i+1 end return sum end",499500,false},
    {"short","function main() return 42 end",42,false},
    {"path","function main() local root='out' local path=root..'/lib'..'/user.tyl' return path=='out/lib/user.tyl' end",1,true},
    {"provider","function main() local info=getProvider('CppInfo') return info~=nil and info.include=='include' end",1,true},
    {"host","function main() return inc(41) end",42,false},
    {"loop","function main() local i,sum=0,0 while i<10 do sum=sum+i i=i+1 end return sum end",45,false},
    {"pipeline","function main() local sum=0 for i=0,999 do if i<500 then sum=sum+i*i end end return sum end",41541750,false},
    {"range1000","function main() local sum=0 for i=0,999 do sum=sum+i end return sum end",499500,false},
    {"loop1000","function main() local i,sum=0,0 while i<1000 do sum=sum+i i=i+1 end return sum end",499500,false},
    {"float1000","function main() local i,sum=0.25,0.125 while i<1000 do sum=sum+i i=i+1 end return sum==499750.125 end",1,true},
    {"map","function main() local m={} m.one=1 m.two=2 return m.two end",2,false}
};
static int inc(lua_State* L) {
    lua_pushnumber(L,luaL_checknumber(L,1)+1);
    return 1;
}
static int provider(lua_State* L) {
    if (strcmp(luaL_checkstring(L,1),"CppInfo")) return 0;
    lua_pushvalue(L,lua_upvalueindex(1));
    return 1;
}
static long long now() {
    return std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now().time_since_epoch()).count();
}
int main(int argc,char** argv) {
    auto start=now();
    assert(argc==3);
    const Case *w=nullptr;
    for (auto& c:cases) if (!strcmp(c.name,argv[1])) w=&c;
    assert(w);
    bool cached=!strcmp(argv[2],"cached");
    lua_State* L=luaL_newstate();
    luaL_openlibs(L);
    if (!strcmp(w->name,"host")) {
        lua_pushcfunction(L,inc,"inc");
        lua_setglobal(L,"inc");
    }
    if (!strcmp(w->name,"provider")) {
        lua_newtable(L);
        lua_pushstring(L,"include");
        lua_setfield(L,-2,"include");
        lua_pushcclosure(L,provider,"getProvider",1);
        lua_setglobal(L,"getProvider");
    }
    size_t size;
    char* code=luau_compile(w->source,strlen(w->source),nullptr,&size);
    assert(luau_load(L,"case",code,size,0)==0);
    free(code);
    assert(lua_pcall(L,0,0,0)==0);
    lua_getglobal(L,"main");
    bool inputs = strstr(w->name, "_arg") != nullptr;
    if(!strcmp(w->name,"array_get_arg")){lua_pushnumber(L,0);lua_pushnumber(L,5);}
    else if(w->alternate){lua_pushnumber(L,320);lua_pushnumber(L,1200);}
    else if(inputs){
        lua_pushstring(L,w->boolean?"out":"two");
        lua_pushstring(L,w->boolean?"obj":"one");
    }
    auto call=[&](bool reuse,int i){
        if(reuse) lua_pushvalue(L,1);
        else lua_getglobal(L,"main");
        if(inputs) lua_pushvalue(L,2+i%2);
        assert(lua_pcall(L,inputs,1,0)==0);
        int expected=inputs && i%2?(w->alternate?w->alternate:w->expected-1):w->expected;
        if(w->boolean) assert(lua_isboolean(L,-1) && lua_toboolean(L,-1)==expected);
        else assert(lua_isnumber(L,-1) && lua_tonumber(L,-1)==expected);
        lua_pop(L,1);
    };
    call(true,0);
    auto first=now()-start;
    start=now();
    for(int i=0;i<2000;i++) call(cached,i);
    printf("%lld %lld\n",first,(now()-start)/2000);
    lua_close(L);
}
