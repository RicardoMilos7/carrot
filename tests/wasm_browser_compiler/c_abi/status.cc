// Freestanding C++ status-return boundary. No exception, C++ library,
// hidden constructor, thread, RTTI or native host permission is required.
// The ordinary scoped destructor still runs on *each* explicit return.
namespace {
struct Scope {
    int *counter;
    ~Scope() noexcept { ++*counter; }
};
}

extern "C" int adjust(int value, int *out, int *cleaned) noexcept {
    Scope scope{cleaned};
    if (value < 0) return 1;
    if (value == 2147483647) return 2;
    *out = value + 1;
    return 0;
}
