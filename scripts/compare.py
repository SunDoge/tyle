#!/usr/bin/env python3
"""Run independent processes to keep RSS peaks attributable to one backend."""
from pathlib import Path
from statistics import median
from subprocess import check_output, run
import os

root = Path(__file__).resolve().parent.parent
os.chdir(root)
out = root / "target" / "comparison"
run(["cargo","build","--locked","--release","-p","tyle-wasm","--examples","--target-dir",out],check=True)
print("backend stripped_B text_B")
for name in ("register","wasmi"):
    path = out / "release" / "examples" / name
    exe = path.with_suffix(".stripped")
    run(["strip","-o",exe,path],check=True)
    text = next(row.split()[1] for row in check_output(["size","-A",exe],text=True).splitlines() if row.startswith(".text "))
    print(name, exe.stat().st_size,text)
    print("case storage instances cold_ns repeat_ns peak_KiB heap_B wasm_B")
    for case in ("short","path","provider","host","loop","float1000","map","storage_map"):
        for storage,n in [("pages",1),("pages",64)]+([("fixed",1),("fixed",64)] if case=="storage_map" else []):
            samples = [list(map(int,check_output([exe,case,str(n),storage], text=True).split())) for _ in range(7)]
            print(case,storage,n,*(median(col) for col in zip(*samples)))
