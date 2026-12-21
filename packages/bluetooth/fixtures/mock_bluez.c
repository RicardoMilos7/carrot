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
extern int sd_bus_request_name(sd_bus *, const char *, uint64_t);
extern int sd_bus_add_fallback(sd_bus *, sd_bus_slot **, const char *, message_fn, void *);
extern int sd_bus_process(sd_bus *, sd_bus_message **);
extern int sd_bus_wait(sd_bus *, uint64_t);
extern const char *sd_bus_message_get_path(sd_bus_message *);
extern int sd_bus_reply_method_errorf(sd_bus_message *, const char *, const char *, ...);
extern const char *sd_bus_message_get_member(sd_bus_message *);
extern int sd_bus_message_new_method_return(sd_bus_message *, sd_bus_message **);
extern int sd_bus_message_new_signal(sd_bus *, sd_bus_message **, const char *, const char *, const char *);
extern int sd_bus_message_open_container(sd_bus_message *, char, const char *);
extern int sd_bus_message_close_container(sd_bus_message *);
extern int sd_bus_message_append_basic(sd_bus_message *, char, const void *);
extern int sd_bus_message_append_array(sd_bus_message *, char, const void *, size_t);
extern int sd_bus_message_enter_container(sd_bus_message *, char, const char *);
extern int sd_bus_message_exit_container(sd_bus_message *);
extern int sd_bus_message_read_basic(sd_bus_message *, char, void *);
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
static const char adapter_path[] = "/org/bluez/hci0";
static const char device_path[] = "/org/bluez/hci0/dev_FA_00_00_00_00_01";
static const char service_path[] = "/org/bluez/hci0/dev_FA_00_00_00_00_01/service001";
static const char char_path[] = "/org/bluez/hci0/dev_FA_00_00_00_00_01/service001/char002";
static const char descriptor_path[] = "/org/bluez/hci0/dev_FA_00_00_00_00_01/service001/char002/desc003";
static const char battery_uuid[] = "0000180f-0000-1000-8000-00805f9b34fb";

static void string_list(sd_bus_message *m, const char *key, const char *one, const char *two) {
    begin(m, 'e', "sv");
    must(sd_bus_message_append_basic(m, 's', key));
    begin(m, 'v', "as");
    begin(m, 'a', "s");
    must(sd_bus_message_append_basic(m, 's', one));
    if (two) must(sd_bus_message_append_basic(m, 's', two));
    end(m); end(m); end(m);
}

static void ad_bytes(sd_bus_message *m, const char *key, char key_type, const void *value) {
    const unsigned char data[] = {0, 0x7f, 0xff};
    const char *array = key_type == 'q' ? "{qv}" : "{sv}";
    const char *variant = key_type == 'q' ? "a{qv}" : "a{sv}";
    begin(m, 'e', "sv");
    must(sd_bus_message_append_basic(m, 's', key));
    begin(m, 'v', variant);
    begin(m, 'a', array);
    begin(m, 'e', key_type == 'q' ? "qv" : "sv");
    must(sd_bus_message_append_basic(m, key_type, value));
    begin(m, 'v', "ay");
    must(sd_bus_message_append_array(m, 'y', data, sizeof(data)));
    end(m); end(m); end(m); end(m); end(m);
}

static void check_filter(sd_bus_message *request) {
    const char *names[] = {"Transport", "UUIDs", "Pattern"};
    const char *values[] = {"le", battery_uuid, "Fix"};
    if (sd_bus_message_enter_container(request, 'a', "{sv}") != 1) exit(5);
    for (size_t i = 0; i < 3; i++) {
        const char *key = NULL, *value = NULL;
        if (sd_bus_message_enter_container(request, 'e', "sv") != 1) exit(5);
        if (sd_bus_message_read_basic(request, 's', &key) != 1 || strcmp(key, names[i])) exit(5);
        if (sd_bus_message_enter_container(request, 'v', i == 1 ? "as" : "s") != 1) exit(5);
        if (i == 1 && sd_bus_message_enter_container(request, 'a', "s") != 1) exit(5);
        if (sd_bus_message_read_basic(request, 's', &value) != 1 || strcmp(value, values[i])) exit(5);
        if (i == 1) must(sd_bus_message_exit_container(request));
        must(sd_bus_message_exit_container(request));
        must(sd_bus_message_exit_container(request));
    }
    must(sd_bus_message_exit_container(request));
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

static void device_fields(sd_bus_message *out, int connected, int resolved) {
    int16_t rssi = -42, tx_power = -12;
    uint16_t company = 0x004c;
    property(out, "Name", 's', "Fixture");
    property(out, "Address", 's', "FA:00:00:00:00:01");
    property(out, "Adapter", 'o', adapter_path);
    property(out, "Connected", 'b', &connected);
    int paired = 0;
    property(out, "Paired", 'b', &paired);
    property(out, "ServicesResolved", 'b', &resolved);
    property(out, "RSSI", 'n', &rssi);
    property(out, "TxPower", 'n', &tx_power);
    property(out, "Ignored", 's', "legacy");
    string_list(out, "UUIDs", battery_uuid, NULL);
    ad_bytes(out, "ManufacturerData", 'q', &company);
    ad_bytes(out, "ServiceData", 's', battery_uuid);
}

static void device_added(sd_bus *bus) {
    sd_bus_message *signal = NULL;
    must(sd_bus_message_new_signal(bus, &signal, "/", "org.freedesktop.DBus.ObjectManager", "InterfacesAdded"));
    must(sd_bus_message_append_basic(signal, 'o', device_path));
    begin(signal, 'a', "{sa{sv}}");
    begin(signal, 'e', "sa{sv}");
    must(sd_bus_message_append_basic(signal, 's', "org.bluez.Device1"));
    begin(signal, 'a', "{sv}"); end(signal); end(signal); end(signal);
    must(sd_bus_send(bus, signal, NULL));
    sd_bus_message_unref(signal);
}

static void link_property_changed(sd_bus *bus, const char *name, int value) {
    sd_bus_message *signal = NULL;
    must(sd_bus_message_new_signal(bus, &signal, device_path, "org.freedesktop.DBus.Properties", "PropertiesChanged"));
    must(sd_bus_message_append_basic(signal, 's', "org.bluez.Device1"));
    begin(signal, 'a', "{sv}");
    property(signal, name, 'b', &value);
    end(signal);
    begin(signal, 'a', "s"); end(signal);
    must(sd_bus_send(bus, signal, NULL));
    sd_bus_message_unref(signal);
}

static void notify_value(sd_bus *bus, const char *path, uint8_t first) {
    const uint8_t value[] = {first, 0, 0xff};
    sd_bus_message *signal = NULL;
    must(sd_bus_message_new_signal(bus, &signal, path, "org.freedesktop.DBus.Properties", "PropertiesChanged"));
    must(sd_bus_message_append_basic(signal, 's', "org.bluez.GattCharacteristic1"));
    begin(signal, 'a', "{sv}");
    begin(signal, 'e', "sv");
    must(sd_bus_message_append_basic(signal, 's', "Value"));
    begin(signal, 'v', "ay");
    must(sd_bus_message_append_array(signal, 'y', value, sizeof(value)));
    end(signal); end(signal); end(signal);
    begin(signal, 'a', "s"); end(signal);
    must(sd_bus_send(bus, signal, NULL));
    sd_bus_message_unref(signal);
}

static int callback(sd_bus_message *request, void *userdata, sd_bus_error *error) {
    (void)error;
    sd_bus *bus = userdata;
    const char *method = sd_bus_message_get_member(request);
    if (!method) return 0;
    const char *path = sd_bus_message_get_path(request);
    if (!strcmp(method, "ReadValue") && path && strstr(path, "/char004")) {
        must(sd_bus_reply_method_errorf(request, "org.bluez.Error.NotAuthorized", "%s", "fixture authorization required"));
        return 1;
    }
    static int filter, scan, connected, notifying, resolved, connects;
    int resolve_after_reply = 0;
    if (!strcmp(method, "SetDiscoveryFilter")) { check_filter(request); filter = 1; }
    else if (!strcmp(method, "StartDiscovery") && filter) scan = 1;
    else if (!strcmp(method, "StopDiscovery") && scan && !connected) scan = 0;
    else if (!strcmp(method, "Connect") && scan && !connected) {
        connected = 1;
        // The first connection resolves after replying to the initial property
        // read. The second is immediate; the third intentionally never resolves.
        resolved = ++connects == 2;
    } else if (!strcmp(method, "Disconnect") && connected && !notifying) {
        connected = resolved = 0;
    }
    else if (!strcmp(method, "StartNotify") && connected && !notifying) notifying = 1;
    else if (!strcmp(method, "StopNotify") && connected && notifying) notifying = 0;
    else if (!strcmp(method, "GetManagedObjects") || !strcmp(method, "GetAll")) {}
    else if (connected && (!strcmp(method, "ReadValue") || !strcmp(method, "WriteValue"))) {}
    else return 0;
    sd_bus_message *out = NULL;
    must(sd_bus_message_new_method_return(request, &out));
    if (!strcmp(method, "GetManagedObjects")) {
        int powered = 1;
        uint16_t mtu = 185;
        begin(out, 'a', "{oa{sa{sv}}}");
        begin_obj(out, adapter_path, "org.bluez.Adapter1");
        property(out, "Powered", 'b', &powered);
        property(out, "Address", 's', "00:00:00:00:00:01");
        end_obj(out);
        begin_obj(out, device_path, "org.bluez.Device1");
        device_fields(out, connected, resolved);
        end_obj(out);
        begin_obj(out, service_path, "org.bluez.GattService1");
        property(out, "Device", 'o', device_path);
        property(out, "UUID", 's', battery_uuid);
        end_obj(out);
        begin_obj(out, char_path, "org.bluez.GattCharacteristic1");
        property(out, "Service", 'o', service_path);
        property(out, "UUID", 's', "00002a19-0000-1000-8000-00805f9b34fb");
        property(out, "MTU", 'q', &mtu);
        string_list(out, "Flags", "read", "notify");
        end_obj(out);
        begin_obj(out, descriptor_path, "org.bluez.GattDescriptor1");
        property(out, "Characteristic", 'o', char_path);
        property(out, "UUID", 's', "00002901-0000-1000-8000-00805f9b34fb");
        end_obj(out);
        end(out);
    } else if (!strcmp(method, "GetAll")) {
        const char *actual = NULL;
        if (sd_bus_message_read_basic(request, 's', &actual) != 1 || !actual || !path) exit(6);
        begin(out, 'a', "{sv}");
        if (!strcmp(actual, "org.bluez.Device1") && !strcmp(path, device_path)) {
            device_fields(out, connected, resolved);
            resolve_after_reply = connected && !resolved && connects == 1;
        } else if (!strcmp(actual, "org.bluez.GattCharacteristic1") && !strcmp(path, char_path) && connected) {
            uint16_t mtu = 185;
            property(out, "MTU", 'q', &mtu);
        } else {
            exit(6);
        }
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
    if (!strcmp(method, "StartDiscovery")) device_added(bus);
    if (!strcmp(method, "Connect") || !strcmp(method, "Disconnect")) {
        link_property_changed(bus, "Connected", connected);
    }
    if (resolve_after_reply) {
        resolved = 1;
        link_property_changed(bus, "ServicesResolved", resolved);
    }
    if (!strcmp(method, "StartNotify")) {
        notify_value(bus, descriptor_path, 0xff); /* no cross-characteristic delivery */
        notify_value(bus, char_path, 0x19);
    }
    if (!strcmp(method, "ReadValue") && notifying && path && !strcmp(path, char_path)) {
        notify_value(bus, char_path, 0x21);
    }
    return 1;
}

int main(void) {
    /* Never use the real bus. The harness must supply a private filesystem socket. */
    const char *address = getenv("CARROT_TEST_BLUEZ_BUS");
    if (!address || strncmp(address, "unix:path=", sizeof("unix:path=") - 1)) return 4;
    sd_bus *bus = NULL;
    must(sd_bus_new(&bus));
    must(sd_bus_set_address(bus, address));
    must(sd_bus_set_bus_client(bus, 1));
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
