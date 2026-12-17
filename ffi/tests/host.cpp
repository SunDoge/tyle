#include "tyle.h"
#include <stdexcept>
#include <cassert>
#include <iostream>
#include <memory>
#include <string_view>

static int32_t offset(uint64_t user, const TyleValue *args, size_t n,
                      TyleValue *result) noexcept {
    if (n != 1 || args[0].tag != TYLE_I64) return 1;
    *result = args[0];
    result->bits += user;
    return 0;
}

int main() {
    constexpr std::string_view src = R"(
        import fn offset(x: i64) -> i64;
        pub fn compute(x: i64) -> i64 { offset(x) }
    )";
    TyleError err{};
    Tyle *raw = nullptr;
    const auto check = [&](int32_t status) {
        if (status != TYLE_OK) throw std::runtime_error(err.message);
    };
    check(tyle_compile(src.data(), src.size(), 32, 1 << 20, &raw, &err));
    std::unique_ptr<Tyle, decltype(&tyle_free)> vm(raw, tyle_free);
    TyleValue arg{TYLE_I64, 9007199254740993ULL, nullptr, 0}, out{};
    auto run = [&](uint64_t fuel) {
        return tyle_call(vm.get(), "compute", 7, &arg, 1, fuel, &out, &err);
    };
    assert(run(100) == TYLE_TRAP);
    assert(std::string_view(err.message) == "PermissionDenied");
    const uint32_t params[] = {TYLE_I64};
    check(tyle_grant(vm.get(), "offset", 6, params, 1, TYLE_I64, 5,
                     offset, 2, &err));
    assert(run(1) == TYLE_TRAP);
    assert(std::string_view(err.message) == "OutOfFuel");
    check(run(100));
    assert(out.tag == TYLE_I64 && out.bits == arg.bits + 2);
    std::cout << out.bits << '\n';
}
