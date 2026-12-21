"""Minimal GATT sensor registered only on the harness's private virtual BlueZ bus."""

import os
import re
import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

from virtual_gate import expected_daemon_pid, select_adapters, validate_socket, verify_bluez_owner

DBUS_PROPERTIES = "org.freedesktop.DBus.Properties"
OBJECT_MANAGER = "org.freedesktop.DBus.ObjectManager"
GATT_SERVICE = "org.bluez.GattService1"
GATT_CHARACTERISTIC = "org.bluez.GattCharacteristic1"
ADVERTISEMENT = "org.bluez.LEAdvertisement1"
SERVICE_UUID = "cc63040f-4189-4746-a3b0-a6c161c71c72"
VALUE_UUID = "cc630410-4189-4746-a3b0-a6c161c71c72"
ROOT = "/carrot/virtual"
SERVICE = ROOT + "/service"
VALUE = SERVICE + "/value"


class Properties(dbus.service.Object):
    @dbus.service.method(DBUS_PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        return self.properties()[interface]


class Application(dbus.service.Object):
    def __init__(self, bus):
        super().__init__(bus, ROOT)
        self.service = SensorService(bus, SERVICE)
        self.value = SensorValue(bus, VALUE)

    @dbus.service.method(OBJECT_MANAGER, out_signature="a{oa{sa{sv}}}")
    def GetManagedObjects(self):
        return {SERVICE: self.service.properties(), VALUE: self.value.properties()}


class SensorService(Properties):
    def properties(self):
        return {GATT_SERVICE: {
            "UUID": dbus.String(SERVICE_UUID),
            "Primary": dbus.Boolean(True),
        }}


class SensorValue(Properties):
    def __init__(self, bus, path):
        super().__init__(bus, path)
        self.value = dbus.Array([0x11, 0x00, 0xF1], signature="y")
        self.notifying = False

    def properties(self):
        return {GATT_CHARACTERISTIC: {
            "UUID": dbus.String(VALUE_UUID),
            "Service": dbus.ObjectPath(SERVICE),
            "Flags": dbus.Array(["read", "write", "notify"], signature="s"),
        }}

    @dbus.service.method(GATT_CHARACTERISTIC, in_signature="a{sv}", out_signature="ay")
    def ReadValue(self, options):
        return self.value[int(options.get("offset", 0)):]

    @dbus.service.method(GATT_CHARACTERISTIC, in_signature="aya{sv}")
    def WriteValue(self, value, options):
        if options.get("offset", 0) != 0 or len(value) != 3:
            raise dbus.exceptions.DBusException("invalid fixture write", name="org.bluez.Error.InvalidValueLength")
        self.value = dbus.Array(value, signature="y")
        if self.notifying:
            self.PropertiesChanged(GATT_CHARACTERISTIC, {"Value": self.value}, [])

    @dbus.service.method(GATT_CHARACTERISTIC)
    def StartNotify(self):
        self.notifying = True

    @dbus.service.method(GATT_CHARACTERISTIC)
    def StopNotify(self):
        self.notifying = False

    @dbus.service.signal(DBUS_PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, invalidated):
        pass


class Advertisement(Properties):
    def properties(self):
        return {ADVERTISEMENT: {
            "Type": dbus.String("peripheral"),
            "LocalName": dbus.String("CTBT"),
            "ServiceUUIDs": dbus.Array([SERVICE_UUID], signature="s"),
        }}

    @dbus.service.method(ADVERTISEMENT)
    def Release(self):
        pass


def main():
    address = os.environ.get("CARROT_TEST_BLUEZ_BUS", "")
    if os.environ.get("CARROT_TEST_BT_VHCI_ACTIVE") != "1" or not address.startswith("unix:path=/"):
        raise SystemExit("use the private virtual HCI harness")
    if len(sys.argv) != 2 or not re.fullmatch(r"hci[0-9]+", sys.argv[1]):
        raise SystemExit("expected one verified virtual adapter name")
    _, peripheral = select_adapters(os.environ.get("CARROT_TEST_BLUETOOTH_VHCI"))
    if peripheral != sys.argv[1] or validate_socket(os.environ.get("CARROT_TEST_BLUETOOTH_VHCI_BUS")) != address:
        raise SystemExit("virtual controller or private bus does not match the provisioned fixture")
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.bus.BusConnection(address)
    owner = verify_bluez_owner(bus, expected_daemon_pid(os.environ.get("CARROT_TEST_BLUETOOTH_VHCI_DAEMON_PID")))
    if owner != os.environ.get("CARROT_TEST_BT_VHCI_OWNER"):
        raise SystemExit("org.bluez changed owners before the peripheral registered")
    path = "/org/bluez/" + sys.argv[1]
    manager = bus.get_object(owner, path)
    adapter = dbus.Interface(manager, DBUS_PROPERTIES)
    if not adapter.Get("org.bluez.Adapter1", "Powered", timeout=5):
        raise SystemExit("the virtual peripheral controller must already be powered")
    gatt = dbus.Interface(manager, "org.bluez.GattManager1")
    advertising = dbus.Interface(manager, "org.bluez.LEAdvertisingManager1")
    app = Application(bus)
    advertisement_path = "/carrot/advertisement"
    advertisement = Advertisement(bus, advertisement_path)
    loop = GLib.MainLoop()
    failed = []

    def fail(error):
        failed.append(error)
        loop.quit()

    def advert_ready():
        print("READY", flush=True)

    def gatt_ready():
        advertising.RegisterAdvertisement(
            dbus.ObjectPath(advertisement_path), {}, reply_handler=advert_ready, error_handler=fail, timeout=8,
        )

    gatt.RegisterApplication(dbus.ObjectPath(ROOT), {}, reply_handler=gatt_ready, error_handler=fail, timeout=8)
    loop.run()
    # Hold the registration objects for the lifetime of the loop.
    _ = app, advertisement
    if failed:
        raise SystemExit(str(failed[0]))


if __name__ == "__main__":
    main()
