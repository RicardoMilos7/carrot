/* Drive app.ct from a Windows window, so its logic can be tested without a phone. */
#include <stdio.h>
#include <stdlib.h>
#include <windows.h>

#include "smoke.h"

static void report(const char *line) {
    printf("SMOKE %s\n", line);
    fflush(stdout);
}

static void frames(int count) {
    for (int n = 0; n < count; n++) {
        MSG message;
        while (PeekMessageW(&message, NULL, 0, 0, PM_REMOVE)) {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        smoke_frame();
        Sleep(8);
    }
}

int main(void) {
    HINSTANCE instance = GetModuleHandleW(NULL);
    WNDCLASSW kind = {.lpfnWndProc = DefWindowProcW, .hInstance = instance, .lpszClassName = L"Smoke"};
    RegisterClassW(&kind);
    HWND window = CreateWindowW(L"Smoke", L"Smoke", WS_POPUP | WS_VISIBLE, 0, 0, 320, 240, NULL, NULL, instance, NULL);
    if (window == NULL) {
        return 1;
    }
    smoke_open(report);
    smoke_attach((uintptr_t)window, (uintptr_t)instance, 320, 240);
    frames(30);
    SetWindowPos(window, NULL, 0, 0, 240, 320, SWP_NOMOVE | SWP_NOZORDER);
    smoke_resize(240, 320);
    frames(30);
    smoke_hold(1);
    smoke_resize(0, 0);
    frames(5);
    smoke_hold(0);
    smoke_resize(240, 320);
    frames(30);
    smoke_detach();
    frames(5);
    smoke_attach((uintptr_t)window, (uintptr_t)instance, 240, 320);
    frames(30);
    smoke_rebuild();
    smoke_attach((uintptr_t)window, (uintptr_t)instance, 240, 320);
    frames(180);
    smoke_detach();
    DestroyWindow(window);
    report("done");
    return 0;
}
