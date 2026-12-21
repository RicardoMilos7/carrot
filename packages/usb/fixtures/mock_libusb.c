/* A synthetic libusb ABI. This fixture has no device or USB bus access. */
#define _POSIX_C_SOURCE 200809L
#include <stdatomic.h>
#include <time.h>
#include <stdint.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>

struct descriptor {
    uint8_t length, kind;
    uint16_t usb_version;
    uint8_t cls, subcls, protocol, packet;
    uint16_t vendor, product, device_version;
    uint8_t manufacturer, product_index, serial, configs;
};
static int context, device, handle, claimed;
struct config_tree;
static struct config_tree *config_owned;
static atomic_int issued, open_gate, open_entered, transfer_entered;
static atomic_int route_mode, opens;
struct iso_packet { uint32_t length, actual; int status; };
struct iso_transfer {
    void *dev;
    uint8_t flags, endpoint, kind;
    uint32_t timeout;
    int status, length, actual;
    void (*callback)(struct iso_transfer *);
    void *userdata;
    unsigned char *buffer;
    int count;
    struct iso_packet packets[];
};
_Static_assert(offsetof(struct iso_transfer, callback) == 32, "callback offset");
_Static_assert(offsetof(struct iso_transfer, packets) == 60, "iso packet ABI");
_Static_assert(sizeof(struct iso_packet) == 12, "iso packet stride");

static struct iso_transfer *iso_active;
static atomic_int iso_mode, iso_frees, iso_cancels, iso_submits, iso_gate;
static int iso_cancelled, iso_pumped;
void mock_iso_reset(int mode) {
    if (iso_active) abort();
    atomic_store(&iso_mode, mode);
    atomic_store(&iso_gate, 0);
    atomic_store(&iso_frees, 0);
    atomic_store(&iso_cancels, 0);
    atomic_store(&iso_submits, 0);
    iso_cancelled = 0;
    iso_pumped = 0;
}
void mock_iso_allow(void) { atomic_store(&iso_gate, 1); }
int mock_iso_frees(void) { return atomic_load(&iso_frees); }
int mock_iso_cancels(void) { return atomic_load(&iso_cancels); }
int mock_iso_submits(void) { return atomic_load(&iso_submits); }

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

int mock_transfer_entered(void) { return atomic_load(&transfer_entered); }
void mock_allow_transfer(void) { atomic_store(&issued, 1); }
void mock_pause_open(void) {
    atomic_store(&open_entered, 0);
    atomic_store(&open_gate, 1);
}
int mock_open_entered(void) { return atomic_load(&open_entered); }
int mock_opens(void) { return atomic_load(&opens); }
void mock_route_mode(int mode) { atomic_store(&route_mode, mode); }
void mock_allow_open(void) { atomic_store(&open_gate, 0); }
static void *devices[] = {&device, 0};

static int driver_capable, driver_attached, driver_detached, driver_retry, driver_restorations;
void mock_driver_reset(int mode) {
    if (claimed || driver_detached) abort();
    driver_capable = mode != 0;
    driver_attached = mode == 1 || mode == 3;
    driver_retry = mode == 3;
    driver_restorations = 0;
}
int mock_driver_restored(void) { return driver_restorations; }

int libusb_init(void **out) { *out = &context; return 0; }
void libusb_exit(void *ctx) {
    if (ctx != &context || callback != NULL || iso_active != NULL || config_owned != NULL) abort();
    atomic_fetch_add(&hotplug_closes, 1);
}
ptrdiff_t libusb_get_device_list(void *ctx, void ***out) { (void)ctx; *out = devices; return 1; }
void libusb_free_device_list(void **list, int unref) { (void)list; (void)unref; }
int libusb_get_device_descriptor(void *dev, struct descriptor *desc) {
    if (dev != &device) return -4;
    *desc = (struct descriptor){18, 1, 0x0200, 0, 0, 0, 64, 0xcafe, 0xf00d, 0x0102, 1, 2, 3, 1};
    return 0;
}
/* Independent layout and lifetime oracle for libusb's cached descriptor
 * tree. It is not derived from the Carrot records or their bindgen input. */
struct config_endpoint {
    uint8_t length, kind, address, attributes;
    uint16_t max_packet;
    uint8_t interval, refresh, synch_address;
    const unsigned char *extra;
    int extra_length;
};
struct config_alternate {
    uint8_t length, kind, number, alternate, num_endpoints, cls, subcls, protocol, str;
    const struct config_endpoint *endpoints;
    const unsigned char *extra;
    int extra_length;
};
struct config_interface {
    const struct config_alternate *alternates;
    int num_alternates;
};
struct config_descriptor {
    uint8_t length, kind;
    uint16_t total;
    uint8_t num_interfaces, value, str, attributes, power;
    const struct config_interface *interfaces;
    const unsigned char *extra;
    int extra_length;
};
struct config_tree {
    struct config_descriptor descriptor;
    struct config_interface interfaces[2];
    struct config_alternate alternates[3];
    struct config_endpoint endpoints[3];
};
static int config_behavior, config_gets, config_frees;

void mock_config_behavior(int behavior) { config_behavior = behavior; }
int mock_config_gets(void) { return config_gets; }
int mock_config_frees(void) { return config_frees; }

int libusb_get_config_descriptor(void *dev, uint8_t index, struct config_descriptor **out) {
    if (dev != &device || index != 0 || !out || config_owned) abort();
    config_gets++;
    if (config_behavior == 1) return -3;
    if (config_behavior == 2) {
        *out = NULL;
        return 0;
    }
    struct config_tree *tree = calloc(1, sizeof(*tree));
    if (!tree) return -11;
    static const unsigned char extra[] = {2, 0xff};
    tree->descriptor =
        (struct config_descriptor){9, 2, 61, 2, 7, 0, 0xa0, 75, tree->interfaces, extra, sizeof(extra)};
    tree->interfaces[0] = (struct config_interface){tree->alternates, 2};
    tree->interfaces[1] = (struct config_interface){tree->alternates + 2, 1};
    tree->alternates[0] = (struct config_alternate){9, 4, 3, 0, 0, 1, 2, 0, 0, NULL, NULL, 0};
    tree->alternates[1] = (struct config_alternate){9, 4, 3, 2, 2, 1, 2, 3, 0, tree->endpoints, NULL, 0};
    tree->alternates[2] = (struct config_alternate){9, 4, 8, 0, 1, 0xff, 0, 0, 0, tree->endpoints + 2, NULL, 0};
    tree->endpoints[0] = (struct config_endpoint){9, 5, 0x85, 1, 0x1234, 4, 1, 0x05, NULL, 0};
    tree->endpoints[1] = (struct config_endpoint){7, 5, 0x05, 2, 512, 0, 0, 0, NULL, 0};
    tree->endpoints[2] = (struct config_endpoint){7, 5, 0x81, 3, 64, 10, 0, 0, NULL, 0};
    switch (config_behavior) {
        case 3: tree->descriptor.total = 57; break; /* endpoint byte budget exceeded */
        case 4: tree->descriptor.interfaces = NULL; break;
        case 5: tree->interfaces[0].num_alternates = -1; break;
        case 6: tree->alternates[1].alternate = 0; break; /* repeated alternate */
        case 7: tree->alternates[1].endpoints = NULL; break;
        case 8: tree->endpoints[1].address = 0x85; break; /* repeated endpoint */
        case 9: tree->alternates[1].number = 4; break; /* different number in one group */
        case 10: tree->alternates[2].number = 3; break; /* repeated group */
        case 11: tree->endpoints[2].address = 0x90; break; /* invalid endpoint */
        case 12: tree->alternates[0].length = 1; break;
        case 13: tree->endpoints[2].kind = 4; break;
        default: break;
    }
    config_owned = tree;
    *out = &tree->descriptor;
    return 0;
}

#ifndef CARROT_USB_MOCK_NO_CONFIG_FREE
void libusb_free_config_descriptor(struct config_descriptor *descriptor) {
    if (!config_owned || descriptor != &config_owned->descriptor) abort();
    config_frees++;
    free(config_owned);
    config_owned = NULL;
}
#endif

uint8_t libusb_get_bus_number(void *dev) { if (removing) abort(); return dev == &device ? 1 : 0; }
uint8_t libusb_get_device_address(void *dev) { return dev == &device ? 2 : 0; }
int libusb_get_device_speed(void *dev) { return dev == &device ? 3 : 0; }
int libusb_get_port_numbers(void *dev, uint8_t *ports, int capacity) {
    if (dev != &device || !ports || capacity != 7) abort();
    switch (atomic_load(&route_mode)) {
        case 1: ports[0] = 3; ports[1] = 6; return 2;
        case 2: return -12;
        case 3: return 8;
        case 4: ports[0] = 0; return 1;
        case 5: memcpy(ports, (uint8_t[]){1,2,3,4,5,6,7}, 7); return 7;
        case 6: return 0;
        default: ports[0] = 3; ports[1] = 5; return 2;
    }
}
int libusb_open(void *dev, void **out) {
    if (dev != &device) return -4;
    struct timespec delay = {0, 1000000L};
    atomic_fetch_add(&opens, 1);
    atomic_store(&open_entered, 1);
    for (unsigned i = 0; i < 500 && atomic_load(&open_gate); i++) nanosleep(&delay, 0);
    if (atomic_load(&open_gate)) return -7;
    *out = &handle;
    return 0;
}
void libusb_close(void *h) { (void)h; if (iso_active || driver_detached || claimed) abort(); }
int libusb_claim_interface(void *h, int iface) { if (h != &handle || iface != 0) return -5; if (driver_attached) return -6; claimed = 1; return 0; }
int libusb_release_interface(void *h, int iface) { if (h != &handle || iface != 0 || !claimed) return -5; claimed = 0; return 0; }
int libusb_set_configuration(void *h, int value) { return h == &handle && value == 1 ? 0 : -2; }
int libusb_set_interface_alt_setting(void *h, int iface, int alt) { return h == &handle && iface == 0 && alt == 1 && claimed ? 0 : -5; }
int libusb_reset_device(void *h) { return h == &handle ? 0 : -4; }
int libusb_clear_halt(void *h, uint8_t ep) { return h == &handle && (ep & 15) == 1 ? 0 : -2; }
int libusb_control_transfer(void *h, uint8_t type, uint8_t req, uint16_t value, uint16_t idx, uint8_t *out, uint16_t len, uint32_t timeout) {
    if (h != &handle || timeout == 0) return -2;
    if (req == 0x51 && type == 0x40) {
        if (len == 0 && out == NULL) return 0;
        if (len != 4 || memcmp(out, "ping", 4) != 0) return -2;
        out[0] = 0;
        return 3;
    }
    if (req != 6 || type != 0x80) return -9;
    if (value == 0x0100 && idx == 0 && len == 18) {
        const uint8_t raw[] = {18, 1, 0, 2, 0, 0, 0, 64, 0xfe, 0xca,
                               0x0d, 0xf0, 2, 1, 1, 2, 3, 1};
        memcpy(out, raw, sizeof(raw));
        return sizeof(raw);
    }
    if ((value == 0x0200 || value == 0x0201) && idx == 0 && (len == 9 || len == 18)) {
        const uint8_t raw[] = {9, 2, 18, 0, 1, 1, 0, 0x80, 50, 9, 4, 0, 0, 0, 0xff, 0, 0, 0};
        memcpy(out, raw, len);
        // A changed configuration between header and body must not be used.
        if (value == 0x0201 && len > 9) out[5] = 2;
        return len;
    }
    if (value == 0x0300 && idx == 0 && len == 255) {
        const uint8_t languages[] = {6, 3, 0x09, 0x04, 0x11, 0x04};
        memcpy(out, languages, sizeof(languages));
        return sizeof(languages);
    }
    if ((value >> 8) != 3 || idx != 0x0409 || len < 4) return -9;
    out[0] = 4; out[1] = 3; out[2] = 'Z'; out[3] = 0;
    return 4;
}
int libusb_bulk_transfer(void *h, uint8_t ep, uint8_t *data, int len, int *actual, uint32_t timeout) {
    if (h != &handle || !claimed || timeout == 0 || len < 1) return -2;
    if ((ep & 15) == 3) {
        atomic_store(&transfer_entered, 1);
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
    if (cap == 0x0101) return driver_capable;
    return cap == 1 && atomic_load(&hotplug_mode) != 1;
}

int libusb_kernel_driver_active(void *h, int iface) {
    if (h != &handle || iface != 0) return -2;
    if (!driver_capable) return -12;
    return driver_attached;
}

int libusb_detach_kernel_driver(void *h, int iface) {
    if (h != &handle || iface != 0) return -2;
    if (!driver_capable) return -12;
    if (!driver_attached) return -5;
    if (claimed) abort();
    driver_attached = 0;
    driver_detached = 1;
    return 0;
}

int libusb_attach_kernel_driver(void *h, int iface) {
    if (h != &handle || iface != 0) return -2;
    if (!driver_capable) return -12;
    if (!driver_detached || claimed) abort();
    if (driver_retry) {
        driver_retry = 0;
        return -6;
    }
    driver_attached = 1;
    driver_detached = 0;
    driver_restorations++;
    return 0;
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

static atomic_int ordinary_mode, ordinary_submits, ordinary_frees, ordinary_cancels;
static unsigned ordinary_polls;

void mock_ordinary_reset(int mode) {
    if (iso_active) abort();
    atomic_store(&ordinary_mode, mode);
    atomic_store(&ordinary_submits, 0);
    atomic_store(&ordinary_frees, 0);
    atomic_store(&ordinary_cancels, 0);
}
int mock_ordinary_submits(void) { return atomic_load(&ordinary_submits); }
int mock_ordinary_frees(void) { return atomic_load(&ordinary_frees); }
int mock_ordinary_cancels(void) { return atomic_load(&ordinary_cancels); }

struct iso_transfer *libusb_alloc_transfer(int count) {
    if (count < 0 || count > 1024) return NULL;
    return calloc(1, sizeof(struct iso_transfer) + (size_t)count * sizeof(struct iso_packet));
}

void libusb_free_transfer(struct iso_transfer *transfer) {
    if (!transfer || transfer == iso_active) abort();
    if (transfer->kind == 1) atomic_fetch_add(&iso_frees, 1);
    else atomic_fetch_add(&ordinary_frees, 1);
    free(transfer);
}

int libusb_submit_transfer(struct iso_transfer *transfer) {
    if (!transfer || transfer->dev != &handle || transfer->flags || transfer->length < 0 ||
        !transfer->userdata || (transfer->length && !transfer->buffer) || !transfer->callback ||
        !transfer->timeout || iso_active) abort();
    if (transfer->kind != 1) {
        if (transfer->count != 0 || (transfer->kind != 0 && transfer->kind != 2 && transfer->kind != 3)) abort();
        if (transfer->kind == 0) {
            if (transfer->endpoint || transfer->length < 8) abort();
        } else {
            if (!claimed) abort();
            if ((transfer->endpoint & 15) == 3) atomic_store(&transfer_entered, 1);
        }
        if (atomic_load(&ordinary_mode) == 4) return -12;
        ordinary_polls = 0;
        iso_cancelled = 0;
        iso_active = transfer;
        atomic_fetch_add(&ordinary_submits, 1);
        return 0;
    }
    if (!claimed || transfer->count != 3 || transfer->length != 14 || (transfer->endpoint & 127) != 5 ||
        transfer->packets[0].length != 5 || transfer->packets[1].length != 3 ||
        transfer->packets[2].length != 6 || iso_active) abort();
    if (!(transfer->endpoint & 128) && memcmp(transfer->buffer, "abcdeFGHijklmn", 14) != 0) abort();
    if (atomic_load(&iso_mode) == 2) return -12;
    iso_cancelled = 0;
    iso_pumped = 0;
    iso_active = transfer;
    atomic_fetch_add(&iso_submits, 1);
    return 0;
}

int libusb_cancel_transfer(struct iso_transfer *transfer) {
    if (transfer != iso_active || iso_cancelled) abort();
    iso_cancelled = 1;
    if (transfer->kind == 1) atomic_fetch_add(&iso_cancels, 1);
    else atomic_fetch_add(&ordinary_cancels, 1);
    return 0;
}

static int mock_iso_pump(void *ctx, struct timeval *timeout, int *completed) {
    if (ctx != &context || !timeout || timeout->tv_sec != 0 ||
        timeout->tv_usec != 50000 || !completed || *completed) abort();
    const int mode = atomic_load(&iso_mode);
    if (mode == 1 && !iso_pumped++) return -4;
    if ((mode == 6 || (mode == 7 && !atomic_load(&iso_gate))) && !iso_cancelled) {
        struct timespec delay = {0, 1000000L};
        nanosleep(&delay, NULL);
        return 0;
    }
    struct iso_transfer *transfer = iso_active;
    transfer->status = iso_cancelled ? 3 : mode == 5 ? 2 : 0;
    if (!iso_cancelled) {
        if (transfer->endpoint & 128) {
            memcpy(transfer->buffer, "AB", 2);
            memcpy(transfer->buffer + 8, "QRSTUV", 6);
        }
        transfer->packets[0].actual = mode == 3 ? 6 : 2;
        transfer->packets[1].status = 2;
        transfer->packets[2].actual = 6;
        if (mode == 4) transfer->count = 4096;
    }
    iso_active = NULL;
    transfer->callback(transfer);
    if (*completed != 1) abort();
    return 0;
}

static uint16_t setup_word(const uint8_t *input, size_t offset) {
    return (uint16_t)input[offset] | ((uint16_t)input[offset + 1] << 8);
}

static int mock_ordinary_pump(void *ctx, struct timeval *timeout, int *completed) {
    if (ctx != &context || !timeout || timeout->tv_sec != 0 ||
        timeout->tv_usec != 50000 || !completed || *completed) abort();
    struct iso_transfer *transfer = iso_active;
    const int mode = atomic_load(&ordinary_mode);
    const int waiting = mode == 1 ||
        (transfer->kind != 0 && (transfer->endpoint & 15) == 3 && !atomic_load(&issued));
    if (mode == 3 && !ordinary_polls++) return -4;
    if (!iso_cancelled && waiting && ordinary_polls++ < transfer->timeout) {
        struct timespec delay = {0, 1000000L};
        nanosleep(&delay, NULL);
        return 0;
    }
    if (iso_cancelled) {
        transfer->status = 3;
        // libusb may have already moved part of the transfer before cancel.
        transfer->actual = 1;
    } else if (waiting) {
        transfer->status = 2;
    } else if (mode == 2) {
        transfer->status = 0;
        transfer->actual = transfer->length + 1;
    } else {
        int status;
        int actual = 0;
        if (transfer->kind == 0) {
            uint8_t *setup = transfer->buffer;
            uint16_t length = setup_word(setup, 6);
            if ((int)length + 8 != transfer->length) abort();
            status = libusb_control_transfer(transfer->dev, setup[0], setup[1], setup_word(setup, 2),
                                             setup_word(setup, 4), length ? setup + 8 : NULL,
                                             length, transfer->timeout);
            if (status >= 0) actual = status;
        } else if (transfer->kind == 2) {
            status = libusb_bulk_transfer(transfer->dev, transfer->endpoint, transfer->buffer,
                                          transfer->length, &actual, transfer->timeout);
        } else {
            status = libusb_interrupt_transfer(transfer->dev, transfer->endpoint, transfer->buffer,
                                               transfer->length, &actual, transfer->timeout);
        }
        switch (status) {
            case -4: transfer->status = 5; break;
            case -7: transfer->status = 2; break;
            case -8: transfer->status = 6; break;
            case -9: transfer->status = 4; break;
            default: transfer->status = status < 0 ? 1 : 0; break;
        }
        transfer->actual = actual;
    }
    iso_active = NULL;
    transfer->callback(transfer);
    if (*completed != 1) abort();
    return 0;
}

int libusb_handle_events_timeout_completed(void *ctx, struct timeval *timeout, int *completed) {
    if (iso_active) {
        return iso_active->kind == 1 ? mock_iso_pump(ctx, timeout, completed) : mock_ordinary_pump(ctx, timeout, completed);
    }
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
