extends SceneTree

func branch(n: int, seed: int, cut: int) -> int:
    var x := seed
    var i := 0
    while i < n:
        if x < cut:
            x = x * 3 + 7
        else:
            x = x - 97
        i += 1
    return x

func affine(n: int, seed: float, scale: float) -> float:
    var x := seed
    var i := 0
    while i < n:
        x = x * scale + 1.0
        i += 1
    return x

func sum_loop(n: int, seed: int, step: int) -> int:
    var x := seed
    var i := 0
    while i < n:
        x += i
        i += step
    return x

func mixed(n: int, seed: int, mask: int) -> int:
    var x := seed
    var i := 0
    while i < n:
        x = (x + i) ^ (x & mask)
        i += 1
    return x

func add(x: int, step: int) -> int:
    return x + step

func calls(n: int, seed: int, step: int) -> int:
    var x := seed
    var i := 0
    while i < n:
        x = add(x, step)
        i += 1
    return x

func lookup(n: int, seed: int, mask: int) -> int:
    var d: Dictionary = {}
    var i := 0
    while i < 128:
        d[i] = i
        i += 1
    var x := seed
    i = 0
    while i < n:
        x += d[i & mask]
        i += 1
    return x

func run_case(test: String, n: int) -> Variant:
    match test:
        "branch": return branch(n, 13, 127)
        "affine": return affine(n, 0.25, 0.999999)
        "sum": return sum_loop(n, 13, 1)
        "mixed": return mixed(n, 13, 127)
        "calls": return calls(n, 13, 1)
        "hot": return lookup(n, 13, 15)
        "lookup": return lookup(n, 13, 127)
    return null

func _init() -> void:
    var args := OS.get_cmdline_user_args()
    var n := int(args[1])
    print("debug=",OS.is_debug_build())
    for sample in 31:
        var answer: Variant = run_case(args[0], n)
        var start := Time.get_ticks_usec()
        for j in 5:
            if run_case(args[0], n) != answer:
                quit(1)
                return
        var elapsed := Time.get_ticks_usec() - start
        print("sample,", elapsed * 200, ",", "%.12f" % answer)
    quit()
