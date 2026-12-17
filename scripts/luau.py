#!/usr/bin/env python3
"""Compare the pinned Luau interpreter and Tyle on the same CPU as quickjs.py."""
import os
from pathlib import Path
from statistics import median
from subprocess import check_output, run

os.chdir(Path(__file__).resolve().parents[1])
out = Path("target/luau-bench")
out.mkdir(exist_ok=True, parents=True)
src = out/"src"
rev = "d991dad59c209f02ffa3579c2451dd45cc0255bb"
if not src.exists():
    run(["git","init",src],check=True)
    run(["git","-C",src,"fetch","--depth=1","https://github.com/luau-lang/luau.git",rev],check=True)
    run(["git","-C",src,"checkout","--detach","FETCH_HEAD"],check=True)
if check_output(["git","-C",src,"rev-parse","HEAD"],text=True).strip()!=rev:
    raise ValueError("unexpected Luau revision")
build=src/"build"
run(["cmake","-G","Ninja","-S",src,"-B",build,"-DCMAKE_BUILD_TYPE=Release",
     "-DLUAU_BUILD_CLI=OFF","-DLUAU_BUILD_TESTS=OFF"],check=True)
run(["cmake","--build",build,"--target","Luau.Compiler","Luau.VM","-j4"],check=True)
luau=out/"luau-host"
run(["g++","-O2","-std=c++17","-I",src/"Compiler/include","-I",src/"VM/include",
     "-I",src/"Common/include","scripts/luau_bench.cpp","-L",build,
     "-lLuau.Compiler","-lLuau.Ast","-lLuau.Bytecode","-lLuau.VM","-lLuau.Common","-o",luau],check=True)
run(["cargo","build","--locked","--release","-p","tyle-wasm","--example","register",
     "--target-dir",out],check=True)
reg=out/"release/examples/register"
cpu=min(os.sched_getaffinity(0))
os.sched_setaffinity(0,{cpu})
print("CPU",cpu,"all times in ns, 11 processes x 2000 calls")
print("case tyle_cold luau_cold tyle_warm luau_warm_named luau_warm_cached")
for case in ("short","path","provider","host","loop","loop1000","range1000","pipeline","float1000","map","path_arg","map_arg","layout_arg",
             "fib","array_get_arg","branch","blend","array_arg","i8_loop","u8_loop","i16_loop","u16_loop","i32_loop","u32_loop","u64_loop","f32_loop"):
    commands=[[reg,case,"1","pages"],[luau,case,"named"],[luau,case,"cached"]]
    samples=[[],[],[]]
    for i in range(11):
        for j in range(3):
            k=(i+j)%3
            samples[k].append(list(map(int,check_output(commands[k]).split()[:2])))
    cold,named,cached=[[median(col) for col in zip(*rows)] for rows in samples]
    print(case,cold[0],named[0],cold[1],named[1],cached[1],flush=True)
