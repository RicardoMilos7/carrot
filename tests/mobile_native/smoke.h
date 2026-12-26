/* The exports of app.ct. Every call belongs on the host's UI thread. */
#ifndef SMOKE_H
#define SMOKE_H
#include <stdint.h>

typedef void (*smoke_report)(const char *line);

void smoke_open(smoke_report report);
void smoke_attach(uint64_t window, uint64_t extra, uint32_t width, uint32_t height);
void smoke_detach(void);
void smoke_resize(uint32_t width, uint32_t height);
void smoke_rebuild(void);
void smoke_frame(void);
void smoke_hold(int32_t held);
int32_t smoke_audio_held(void);

#endif
