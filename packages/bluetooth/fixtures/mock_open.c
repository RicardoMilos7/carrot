/* Route only the fixture's open call to the anonymous private loopback bus.
 * Every sd-bus message/transport operation still uses real libsystemd. */
#include <errno.h>
#include <stdlib.h>
#include <string.h>
typedef struct sd_bus sd_bus;
extern int sd_bus_new(sd_bus **);
extern int sd_bus_set_address(sd_bus *, const char *);
extern int sd_bus_set_bus_client(sd_bus *, int);
extern int sd_bus_set_anonymous(sd_bus *, int);
extern int sd_bus_start(sd_bus *);
extern sd_bus *sd_bus_unref(sd_bus *);
int sd_bus_open_system(sd_bus **out) {
    const char *address = getenv("DBUS_SYSTEM_BUS_ADDRESS");
    if (!address || strncmp(address, "tcp:host=127.0.0.1,", 19)) return -EINVAL;
    sd_bus *bus = NULL;
    int result = sd_bus_new(&bus);
    if (result < 0) return result;
    result = sd_bus_set_address(bus, address);
    if (result >= 0) result = sd_bus_set_bus_client(bus, 1);
    if (result >= 0) result = sd_bus_set_anonymous(bus, 1);
    if (result >= 0) result = sd_bus_start(bus);
    if (result < 0) { sd_bus_unref(bus); return result; }
    *out = bus;
    return result;
}
