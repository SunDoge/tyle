#include "tyle.h"
#include <cassert>
#include <future>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <thread>

// The worker receives owned data and an opaque token. Only the owner thread
// accesses the VM. This example has at most one request in flight.
struct Reply {
    size_t id;
    std::string text;
};
static std::future<Reply> worker;
static const auto owner = std::this_thread::get_id();
static int32_t start(uint64_t, size_t id, const TyleValue *args, size_t n) noexcept {
    try {
        assert(std::this_thread::get_id() == owner);
        if (n != 1 || args[0].tag != TYLE_STR) return 1;
        std::string key(reinterpret_cast<const char *>(args[0].data), args[0].len);
        worker = std::async(std::launch::async, [key = std::move(key), id] {
            assert(std::this_thread::get_id() != owner);
            return Reply{id, key == "theme" ? "深色" : ""};
        });
        return 0;
    } catch (...) {
        return 1;
    }
}

int main() {
    constexpr std::string_view src = R"(
        #[suspend] import fn lookup(key: str) -> Result<str, i64>;
        pub fn title(key: str) -> str {
            match lookup(key) {
                .Ok(value) => "Editor: " + value,
                .Err(_) => "unknown",
            }
        }
    )";
    TyleError error{};
    auto check = [&](int32_t status) {
        if (status != TYLE_OK) throw std::runtime_error(error.message);
    };
    Tyle *raw = nullptr;
    check(tyle_compile(src.data(), src.size(), 16, 1 << 20, &raw, &error));
    std::unique_ptr<Tyle, decltype(&tyle_free)> vm(raw, tyle_free);
    uint32_t result{};
    constexpr std::string_view name = "Result<str,i64>";
    check(tyle_type(raw, name.data(), name.size(), &result, &error));
    uint32_t param = TYLE_STR;
    check(tyle_grant_suspend(raw, "lookup", 6, &param, 1, result, 5,
                             start, nullptr, 0, &error));
    auto title = [&](std::string key) {
        TyleValue input{TYLE_STR, 0, reinterpret_cast<const uint8_t *>(key.data()), key.size()};
        check(tyle_begin(raw, "title", 5, &input, 1, 1000, &error));
        key.clear();
        for (;;) {
            TyleValue out{};
            int status = tyle_resume(raw, 32, &out, &error);
            if (status == TYLE_PAUSED) continue;
            if (status == TYLE_WAITING) {
                // A GUI would return to its event loop and handle a ready
                // notification instead of waiting here.
                auto reply = worker.get();
                bool missing = reply.text.empty();
                TyleValue payload = missing
                    ? TyleValue{TYLE_I64, 404, nullptr, 0}
                    : TyleValue{TYLE_STR, 0, reinterpret_cast<const uint8_t *>(reply.text.data()), reply.text.size()};
                TyleValue value{result, missing ? 1u : 0u, reinterpret_cast<const uint8_t *>(&payload), 1};
                check(tyle_complete(raw, reply.id, &value, &error));
                continue;
            }
            check(status);
            assert(out.tag == TYLE_STR);
            return std::string(reinterpret_cast<const char *>(out.data), out.len);
        }
    };
    assert(title("theme") == "Editor: 深色");
    assert(title("missing") == "unknown");
}
