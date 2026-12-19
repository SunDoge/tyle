return function(n: number, seed: number, cut: number): number
    local x = seed
    local i = 0
    while i < n do
        if x < cut then x = x * 3 + 7 else x = x - 97 end
        i += 1
    end
    return x
end
