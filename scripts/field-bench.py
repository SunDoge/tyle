"""Median VM time in milliseconds. Pass one or more release tyle executables."""
import json
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path


def program(width, setup, field, external):
    fields = ",".join(f"x{i}:i64" for i in range(width))
    init = ",".join(f"x{i}:0" for i in range(width))
    loop = f"for i in 0..10000 {{ {field} += 1; }}"
    helper = ""
    if external:
        helper = f"fn update(b:&mut S) {{ {loop} }}"
        loop = "update(&mut a);"
    return (f"struct S {{ {fields} }} {helper} "
            f"fn main()->i64 {{ let mut a=S{{{init}}}; {setup} {loop} a.x0 }}")


def measure(source, binaries):
    samples = [[] for _ in binaries]
    for i in range(9):
        order = list(enumerate(binaries))
        for index, binary in (order if i % 2 == 0 else reversed(order)):
            result = subprocess.run(
                [binary, "run", "--profile", "--fuel", "100000000", source],
                capture_output=True, text=True, check=True,
            )
            if result.stdout.strip() != "10000":
                raise ValueError(result.stdout)
            if i >= 2:
                samples[index].append(json.loads(result.stderr)["execution_ns"])
    return [round(statistics.median(row) / 1e6, 3) for row in samples]


if __name__ == "__main__":
    binaries = sys.argv[1:] or ["target/release/tyle"]
    print("fields case", *binaries)
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "fields.tyl"
        for count in (1, 8, 32):
            for case, binding, target in [
                ("value", "", "a.x0"),
                ("local", "let b=&mut a;", "b.x0"),
                ("projection", "let b=&mut a.x0;", "b.*"),
                ("parameter", "", "b.x0"),
            ]:
                path.write_text(program(count, binding, target, case == "parameter"))
                print(count, case, *measure(path, binaries))
