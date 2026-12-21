"""Refuse physical USB devices; discover only a preprovisioned Linux Gadget Zero."""

from dataclasses import dataclass
from pathlib import Path
import re


class EmulatorMissing(Exception):
    """The isolated fixture was not provisioned."""


@dataclass(frozen=True)
class Gadget:
    controller: str
    device: str
    bus: int
    address: int


def find_gadget(sysfs=Path("/sys")):
    devices = sysfs / "bus/usb/devices"
    if not devices.is_dir():
        raise EmulatorMissing("Linux USB sysfs is unavailable")
    platform = sysfs / "devices/platform"
    drivers = sysfs / "bus/platform/drivers/dummy_hcd"
    if not drivers.is_dir():
        raise EmulatorMissing("no provisioned dummy_hcd driver")
    candidates = []
    for entry in devices.iterdir():
        if not re.fullmatch(r"[0-9]+-[0-9]+(?:\.[0-9]+)*", entry.name):
            continue
        endpoint = entry.resolve(strict=False)
        if not endpoint.is_relative_to(platform):
            continue
        parts = endpoint.relative_to(platform).parts
        if len(parts) < 3 or not re.fullmatch(r"dummy_hcd\.[0-9]+", parts[0]):
            continue
        controller = platform / parts[0]
        if (drivers / parts[0]).resolve(strict=False) != controller:
            continue
        try:
            vendor = (endpoint / "idVendor").read_text().strip().lower()
            product = (endpoint / "idProduct").read_text().strip().lower()
        except FileNotFoundError:
            continue
        except OSError as why:
            raise ValueError(f"cannot identify virtual USB device {entry.name}: {why}") from why
        if (vendor, product) != ("0525", "a4a0"):
            continue
        try:
            name = (endpoint / "product").read_text().strip()
            bus = int((endpoint / "busnum").read_text().strip())
            address = int((endpoint / "devnum").read_text().strip())
        except (OSError, ValueError) as why:
            raise ValueError(f"incomplete Gadget Zero metadata for {entry.name}: {why}") from why
        if name != "Gadget Zero":
            continue
        bus_text, _, route = entry.name.partition("-")
        route_parts = route.split(".")
        ancestry = tuple(f"{bus}-" + ".".join(route_parts[:i + 1])
                         for i in range(len(route_parts)))
        if not (1 <= bus <= 255 and 1 <= address <= 127 and bus_text == str(bus)
                and len(route_parts) <= 7
                and all(part == str(int(part)) and 1 <= int(part) <= 255
                        for part in route_parts)
                and parts[1] == f"usb{bus}" and parts[2:] == ancestry):
            raise ValueError(f"inconsistent Gadget Zero bus/address for {entry.name}")
        candidates.append(Gadget(parts[0], entry.name, bus, address))
    if not candidates:
        raise EmulatorMissing("no standard g_zero Gadget Zero under a bound dummy_hcd")
    if len(candidates) != 1:
        raise ValueError("ambiguous emulation fixture: more than one dummy_hcd Gadget Zero")
    return candidates[0]
