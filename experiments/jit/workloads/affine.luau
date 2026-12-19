return function(n: number, seed: number, scale: number): number
    local x = seed
    local i = 0
    while i < n do
        x = x * scale + 1
        i += 1
    end
    return x
end
