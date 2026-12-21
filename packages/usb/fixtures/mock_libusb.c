/* A synthetic libusb ABI. This fixture has no device or USB bus access. */
#define _POSIX_C_SOURCE 200809L
#include <stdatomic.h>
#include <time.h>
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <sys/time.h>

struct descriptor {
    uint8_t length, kind;
    uint16_t usb_version;
    uint8_t cls, subcls, protocol, packet;
    uint16_t vendor, product, device_version;
    uint8_t manufacturer, product_index, serial, configs;
};
static int context, device, handle, claimed;
static atomic_int issued;
typedef int (*hotplug_cb)(void *ctx, void *dev, int event, void *data);
static hotplug_cb callback;
static void *callback_data;
static atomic_int hotplug_mode, hotplug_gate, hotplug_closes, hotplug_enters;
static int delivered, removing;

void mock_hotplug_reset(int mode) {
    atomic_store(&hotplug_mode, mode);
    atomic_store(&hotplug_gate, 0);
    atomic_store(&hotplug_closes, 0);
    atomic_store(&hotplug_enters, 0);
}
void mock_hotplug_release(void) { atomic_store(&hotplug_gate, 1); }
int mock_hotplug_closed(void) { return atomic_load(&hotplug_closes); }
int mock_hotplug_entered(void) { return atomic_load(&hotplug_enters); }

void mock_allow_transfer(void) { atomic_store(&issued, 1); }
static void *devices[] = {&device, 0};

int libusb_init(void **out) { *out = &context; return 0; }
void libusb_exit(void *ctx) {
    if (ctx != &context || callback != NULL) abort();
    atomic_fetch_add(&hotplug_closes, 1);
}
ptrdiff_t libusb_get_device_list(void *ctx, void ***out) { (void)ctx; *out = devices; return 1; }
void libusb_free_device_list(void **list, int unref) { (void)list; (void)unref; }
int libusb_get_device_descriptor(void *dev, struct descriptor *desc) {
    if (dev != &device) return -4;
    *desc = (struct descriptor){18, 1, 0x0200, 0, 0, 0, 64, 0xcafe, 0xf00d, 0x0102, 1, 2, 3, 1};
    return 0;
}
uint8_t libusb_get_bus_number(void *dev) { if (removing) abort(); return dev == &device ? 1 : 0; }
uint8_t libusb_get_device_address(void *dev) { return dev == &device ? 2 : 0; }
int libusb_get_device_speed(void *dev) { return dev == &device ? 3 : 0; }
int libusb_open(void *dev, void **out) { if (dev != &device) return -4; *out = &handle; return 0; }
void libusb_close(void *h) { (void)h; }
int libusb_claim_interface(void *h, int iface) { if (h != &handle || iface != 0) return -5; claimed = 1; return 0; }
int libusb_release_interface(void *h, int iface) { if (h != &handle || iface != 0 || !claimed) return -5; claimed = 0; return 0; }
int libusb_set_configuration(void *h, int value) { return h == &handle && value == 1 ? 0 : -2; }
int libusb_set_interface_alt_setting(void *h, int iface, int alt) { return h == &handle && iface == 0 && alt == 1 && claimed ? 0 : -5; }
int libusb_reset_device(void *h) { return h == &handle ? 0 : -4; }
int libusb_clear_halt(void *h, uint8_t ep) { return h == &handle && (ep & 15) == 1 ? 0 : -2; }
int libusb_control_transfer(void *h, uint8_t type, uint8_t req, uint16_t value, uint16_t idx, uint8_t *out, uint16_t len, uint32_t timeout) {
    if (h != &handle || timeout == 0) return -2;
    if (req != 6 || (value >> 8) != 3 || !(type & 128) || idx != 0x0409 || len < 4) return -9;
    out[0] = 4; out[1] = 3; out[2] = 'Z'; out[3] = 0;
    return 4;
}
int libusb_bulk_transfer(void *h, uint8_t ep, uint8_t *data, int len, int *actual, uint32_t timeout) {
    if (h != &handle || !claimed || timeout == 0 || len < 1) return -2;
    if ((ep & 15) == 3) {
        struct timespec delay = {0, 1000000L};
        for (uint32_t i = 0; i < timeout && !atomic_load(&issued); i++) nanosleep(&delay, 0);
        if (!atomic_load(&issued)) return -7;
    } else if ((ep & 15) != 1) return -9;
    if (ep & 128) data[0] = 0x42;
    *actual = 1;
    return 0;
}
int libusb_interrupt_transfer(void *h, uint8_t ep, uint8_t *data, int len, int *actual, uint32_t timeout) {
    return libusb_bulk_transfer(h, ep, data, len, actual, timeout);
}


int libusb_has_capability(uint32_t cap) {
    return cap == 1 && atomic_load(&hotplug_mode) != 1;
}

int libusb_hotplug_register_callback(void *ctx, int events, int flags, int vendor, int product,
                                    int class_code, hotplug_cb cb, void *data, int *out) {
    int mode = atomic_load(&hotplug_mode);
    if (mode == 2) return -3;
    if (ctx != &context || events != 3 || (flags & ~1) || callback || !cb || !data || !out ||
        (vendor != -1 && vendor != 0xcafe) || (product != -1 && product != 0xf00d) ||
        class_code != -1) return -2;
    callback = cb;
    callback_data = data;
    delivered = 0;
    *out = 4;
    if (flags & 1) {
        if (callback(ctx, &device, 1, callback_data) != 0) abort();
    }
    if (mode == 3) {
        for (int i = 0; i < 80; i++) {
            if (callback(ctx, &device, 1, callback_data) != 0) abort();
        }
    }
    return 0;
}

void libusb_hotplug_deregister_callback(void *ctx, int cookie) {
    if (ctx != &context || cookie != 4 || !callback || !callback_data) abort();
    callback = NULL;
    callback_data = NULL;
}

int libusb_handle_events_timeout_completed(void *ctx, struct timeval *timeout, int *completed) {
    if (ctx != &context || !callback || !timeout || timeout->tv_sec != 0 ||
        timeout->tv_usec != 50000 || completed != NULL) abort();
    atomic_fetch_add(&hotplug_enters, 1);
    int mode = atomic_load(&hotplug_mode);
    if (mode == 4) return -4;
    if (mode == 0 && !delivered && atomic_load(&hotplug_gate)) {
        delivered = 1;
        removing = 1;
        if (callback(ctx, &device, 2, callback_data) != 0) abort();
        removing = 0;
    }
    struct timespec delay = {0, 1000000L};
    nanosleep(&delay, NULL);
    return 0;
}
