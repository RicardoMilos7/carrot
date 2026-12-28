// Keep the full frame live across a call, even with optimization (WB10).
#ifndef FRAME_SIZE
#define FRAME_SIZE 100000
#endif

__attribute__((noinline)) static int fill(volatile unsigned char *bytes, int n) {
    int sum = 0;
    for (int i = 0; i < n; ++i) {
        bytes[i] = (unsigned char)i;
        sum += bytes[i];
    }
    return sum;
}

int deep(void) {
    volatile unsigned char bytes[FRAME_SIZE];
    return fill(bytes, FRAME_SIZE);
}
