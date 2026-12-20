return function(n: number, seed: number, step: number): number
    local x = seed
    local i = 0
    while i < n do
        x += i
        i += step
    end
    return x
end
