# Recorded USB descriptor fixtures

The device fixtures contain the device descriptor followed by the first
configuration and its complete nested descriptor stream. The hex is copied
from these public captures without packet headers, individual serial
numbers, or transfer payloads:

- `keyboard.hex`: Konami CPJ1 / Sejin USB JIS Mini Keyboard (`0510:0002`),
  [USBTreeView capture](https://github.com/jackun/USBqemu-wheel/issues/47).
  The class-specific HID descriptor appears between the interface and its
  interrupt IN endpoint. `keyboard_product.hex` is the separately captured
  public model-name string descriptor from the same dump.
- `flash.hex`: Kingston DataTraveler 2.0 (`0951:1665`),
  [high-speed USBTreeView capture](https://www.usbzh.com/article/detail-679.html).
  Uses a SCSI bulk-only interface and two 512-byte endpoints. The separate
  other-speed configuration in the source is not part of this fixture.
- `composite_audio.hex`: Cayin RU7 (`2d87:c002`),
  [raw device/configuration capture](https://github.com/Ma145/decent-player/blob/main/docs/driver/05-cayin-ru7-hardware-reference.md#raw-usb-descriptors-hex-dump).
  The 311-byte configuration includes an interface association, two distinct
  interface numbers, four nonzero streaming alternates, and isochronous
  playback and feedback endpoints.

These are offline parser fixtures, not a claim that the native USB path was
tested with those devices.
