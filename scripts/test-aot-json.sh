#!/usr/bin/env bash
# Deterministic sanitizer smoke test for generated JSON code on Linux.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo build --locked -p tyle-cli --features aot
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

cat >"$work/schema.tyl" <<'TYL'
enum Event { Idle, Count(i64), Pair(str, f64), Move { x:u64 } }
struct Row { a:Map<str,Vec<Event>>, b:Option<u8> }
fn main()->str {
    let r = try {
        let row = json::decode(Row, "{}")?;
        json::encode(row)?
    };
    r.unwrap_or("bad")
}
TYL
target/debug/tyle aot "$work/schema.tyl" > "$work/test.c"
cat >>"$work/test.c" <<'C'
static bool roundtrip(TyIsolate *s, unsigned id, const char *input) {
    ty_reset(s);
    if (setjmp(s->escape)) abort();
    TyValue text = ty_text(s, (const uint8_t *)input, strlen(input));
    TyValue parsed = ty_json_decode(s, id, text);
    if (parsed.bits) return false;
    TyValue encoded = ty_json_encode(s, id, parsed.obj->fields.data[0]);
    if (encoded.bits) abort();
    TyValue canonical = encoded.obj->fields.data[0];
    TyValue again = ty_json_decode(s, id, canonical);
    if (again.bits) abort();
    TyValue second = ty_json_encode(s, id, again.obj->fields.data[0]);
    if (second.bits || !ty_equal(&canonical, &second.obj->fields.data[0])) abort();
    return true;
}
int main(void) {
    unsigned id = 0;
    size_t count = sizeof(ty_names)/sizeof(ty_names[0]);
    while (id < count && strcmp(ty_names[id],"Row")) ++id;
    if (id == count) return 1;
    TyIsolate *s = ty_isolate_new();
    if (!s) return 1;
    char line[8192];
    size_t total = 0, valid = 0;
    while (fgets(line,sizeof(line),stdin)) {
        valid += roundtrip(s,id,line);
        ++total;
    }
    ty_isolate_drop(s);
    printf("%zu inputs, %zu canonical round trips\n", total, valid);
    return valid && valid < total ? 0 : 1;
}
C
cc -std=c11 -DTY_NO_MAIN -O1 -g -ffp-contract=off -fno-omit-frame-pointer \
    -fsanitize=address,undefined -fno-sanitize-recover=all "$work/test.c" -lm -o "$work/check"
python3 - <<'PY' | "$work/check"
import json
import random
import string

random.seed(321)
events = ["Idle", {"Count": -(2**63)}, {"Pair": ["🌍\nΩ", -1.25e-5]}, {"Move": {"x": 2**64-1}}]
seed = json.dumps({"a": {"abc": events}, "b": None})
print(seed)
for _ in range(20000):
    text = seed
    for _ in range(random.randrange(1, 8)):
        i = random.randrange(len(text))
        byte = random.choice(string.printable[:94] + '\\\\"')
        text = text[:i] + byte + text[i+random.randrange(3):]
    print(text)
PY
