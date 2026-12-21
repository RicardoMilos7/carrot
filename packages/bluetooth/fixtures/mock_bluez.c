/* Private local-bus BlueZ fixture; no real service or radio is used. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct sd_bus sd_bus;
typedef struct sd_bus_message sd_bus_message;
typedef struct sd_bus_slot sd_bus_slot;
typedef struct sd_bus_error sd_bus_error;
typedef int (*message_fn)(sd_bus_message *, void *, sd_bus_error *);
extern int sd_bus_new(sd_bus **);
extern int sd_bus_set_address(sd_bus *, const char *);
extern int sd_bus_set_bus_client(sd_bus *, int);
extern int sd_bus_start(sd_bus *);
extern int sd_bus_set_anonymous(sd_bus *, int);
extern int sd_bus_request_name(sd_bus *, const char *, uint64_t);
extern int sd_bus_add_fallback(sd_bus *, sd_bus_slot **, const char *, message_fn, void *);
extern int sd_bus_process(sd_bus *, sd_bus_message **);
extern int sd_bus_wait(sd_bus *, uint64_t);
extern const char *sd_bus_message_get_member(sd_bus_message *);
extern int sd_bus_message_new_method_return(sd_bus_message *, sd_bus_message **);
extern int sd_bus_message_open_container(sd_bus_message *, char, const char *);
extern int sd_bus_message_close_container(sd_bus_message *);
extern int sd_bus_message_append_basic(sd_bus_message *, char, const void *);
extern int sd_bus_message_append_array(sd_bus_message *, char, const void *, size_t);
extern int sd_bus_message_read_array(sd_bus_message *, char, const void **, size_t *);
extern sd_bus_message *sd_bus_message_unref(sd_bus_message *);
extern int sd_bus_send(sd_bus *, sd_bus_message *, uint64_t *);

static void must(int status) {
    if (status < 0) { fprintf(stderr, "fixture sd-bus status %d\n", status); exit(1); }
}
static void begin(sd_bus_message *m, char kind, const char *contents) {
    must(sd_bus_message_open_container(m, kind, contents));
}
static void end(sd_bus_message *m) {
    must(sd_bus_message_close_container(m));
}
static void property(sd_bus_message *m, const char *key, char type, const void *value) {
    char signature[] = {type, 0};
    begin(m, 'e', "sv");
    must(sd_bus_message_append_basic(m, 's', key));
    begin(m, 'v', signature);
    must(sd_bus_message_append_basic(m, type, value));
    end(m); end(m);
}
static void begin_obj(sd_bus_message *m, const char *path, const char *iface) {
    begin(m, 'e', "oa{sa{sv}}");
    must(sd_bus_message_append_basic(m, 'o', path));
    begin(m, 'a', "{sa{sv}}");
    begin(m, 'e', "sa{sv}");
    must(sd_bus_message_append_basic(m, 's', iface));
    begin(m, 'a', "{sv}");
}
static void end_obj(sd_bus_message *m) { end(m); end(m); end(m); end(m); }

static int callback(sd_bus_message *request, void *userdata, sd_bus_error *error) {
    (void)error;
    sd_bus *bus = userdata;
    const char *method = sd_bus_message_get_member(request);
    if (!method) return 0;
    static int filter, scan, connected;
    if (!strcmp(method, "SetDiscoveryFilter")) filter = 1;
    else if (!strcmp(method, "StartDiscovery") && filter) scan = 1;
    else if (!strcmp(method, "StopDiscovery") && scan && !connected) scan = 0;
    else if (!strcmp(method, "Connect") && scan) connected = 1;
    else if (!strcmp(method, "Disconnect") && connected) connected = 0;
    else if (!strcmp(method, "GetManagedObjects")) {}
    else if (connected && (!strcmp(method, "ReadValue") || !strcmp(method, "WriteValue"))) {}
    else return 0;
    sd_bus_message *out = NULL;
    must(sd_bus_message_new_method_return(request, &out));
    if (!strcmp(method, "GetManagedObjects")) {
        int powered = 1;
        int16_t rssi = -42;
        begin(out, 'a', "{oa{sa{sv}}}");
        begin_obj(out, "/org/bluez/hci0", "org.bluez.Adapter1");
        property(out, "Powered", 'b', &powered);
        property(out, "Address", 's', "00:00:00:00:00:01");
        end_obj(out);
        begin_obj(out, "/org/bluez/hci0/dev_FA_00_00_00_00_01", "org.bluez.Device1");
        property(out, "Name", 's', "Fixture");
        property(out, "RSSI", 'n', &rssi);
        property(out, "Ignored", 's', "legacy");
        end_obj(out);
        begin_obj(out, "/org/bluez/hci0/dev_FA_00_00_00_00_01/service001/char002", "org.bluez.GattCharacteristic1");
        property(out, "UUID", 's', "00002a19-0000-1000-8000-00805f9b34fb");
        end_obj(out);
        end(out);
    } else if (!strcmp(method, "ReadValue")) {
        const unsigned char bytes[] = {0, 0x7f, 0xff};
        must(sd_bus_message_append_array(out, 'y', bytes, sizeof(bytes)));
    } else if (!strcmp(method, "WriteValue")) {
        const void *ptr = NULL;
        size_t used = 0;
        must(sd_bus_message_read_array(request, 'y', &ptr, &used));
        if (used != 3 || memcmp(ptr, "abc", 3)) exit(2);
    }
    must(sd_bus_send(bus, out, NULL));
    sd_bus_message_unref(out);
    return 1;
}

int main(void) {
    /* Never use the real bus. The harness must supply a private loopback address. */
    const char *address = getenv("DBUS_SYSTEM_BUS_ADDRESS");
    if (!address || strncmp(address, "tcp:host=127.0.0.1,", 19)) return 4;
    sd_bus *bus = NULL;
    must(sd_bus_new(&bus));
    must(sd_bus_set_address(bus, address));
    must(sd_bus_set_bus_client(bus, 1));
    must(sd_bus_set_anonymous(bus, 1));
    must(sd_bus_start(bus));
    must(sd_bus_request_name(bus, "org.bluez", 0));
    must(sd_bus_add_fallback(bus, NULL, "/", callback, bus));
    puts("ready");
    fflush(stdout);
    for (;;) {
        int n = sd_bus_process(bus, NULL);
        must(n);
        if (!n) must(sd_bus_wait(bus, UINT64_MAX));
    }
}
