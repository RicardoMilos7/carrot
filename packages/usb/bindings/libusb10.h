/* Reviewed declaration-only subset of the libusb 1.0 API.
 * Signatures: https://libusb.sourceforge.io/api-1.0/libusb_8h_source.html
 * All supported native targets are 64-bit, including Windows (`LIBUSB_CALL`
 * has the ordinary native calling convention there). Control/data buffers
 * and callbacks are used only through the lifetime checks in the wrapper.
 */
typedef struct libusb_context libusb_context;
typedef struct libusb_device libusb_device;
typedef struct libusb_device_handle libusb_device_handle;
struct libusb_transfer;
struct timeval;
typedef __INTPTR_TYPE__ libusb_count;

struct libusb_device_descriptor {
    unsigned char bLength, bDescriptorType;
    unsigned short bcdUSB;
    unsigned char bDeviceClass, bDeviceSubClass, bDeviceProtocol, bMaxPacketSize0;
    unsigned short idVendor, idProduct, bcdDevice;
    unsigned char iManufacturer, iProduct, iSerialNumber, bNumConfigurations;
};

/* Descriptor trees returned by libusb_get_config_descriptor. All multibyte
 * fields are host-endian and the complete tree is owned by the config. */
struct libusb_endpoint_descriptor {
    unsigned char bLength, bDescriptorType, bEndpointAddress, bmAttributes;
    unsigned short wMaxPacketSize;
    unsigned char bInterval, bRefresh, bSynchAddress;
    const unsigned char *extra;
    int extra_length;
};

struct libusb_interface_descriptor {
    unsigned char bLength, bDescriptorType, bInterfaceNumber, bAlternateSetting;
    unsigned char bNumEndpoints, bInterfaceClass, bInterfaceSubClass, bInterfaceProtocol, iInterface;
    const struct libusb_endpoint_descriptor *endpoint;
    const unsigned char *extra;
    int extra_length;
};

struct libusb_interface {
    const struct libusb_interface_descriptor *altsetting;
    int num_altsetting;
};

struct libusb_config_descriptor {
    unsigned char bLength, bDescriptorType;
    unsigned short wTotalLength;
    unsigned char bNumInterfaces, bConfigurationValue, iConfiguration, bmAttributes, MaxPower;
    const struct libusb_interface *interface;
    const unsigned char *extra;
    int extra_length;
};

typedef int (*libusb_hotplug_callback_fn)(libusb_context *, libusb_device *, int, void *);

int libusb_init(libusb_context **ctx);
void libusb_exit(libusb_context *ctx);
libusb_count libusb_get_device_list(libusb_context *ctx, libusb_device ***list);
void libusb_free_device_list(libusb_device **list, int unref_devices);
int libusb_get_device_descriptor(libusb_device *dev, struct libusb_device_descriptor *desc);
int libusb_get_config_descriptor(libusb_device *dev, unsigned char config_index,
                                 struct libusb_config_descriptor **config);
void libusb_free_config_descriptor(struct libusb_config_descriptor *config);
unsigned char libusb_get_bus_number(libusb_device *dev);
unsigned char libusb_get_device_address(libusb_device *dev);
int libusb_get_device_speed(libusb_device *dev);
int libusb_get_port_numbers(libusb_device *dev, unsigned char *ports, int capacity);
int libusb_open(libusb_device *dev, libusb_device_handle **handle);
void libusb_close(libusb_device_handle *handle);
int libusb_claim_interface(libusb_device_handle *handle, int interface_number);
int libusb_release_interface(libusb_device_handle *handle, int interface_number);
int libusb_set_configuration(libusb_device_handle *handle, int configuration);
int libusb_set_interface_alt_setting(libusb_device_handle *handle, int interface_number, int alternate_setting);
int libusb_reset_device(libusb_device_handle *handle);
int libusb_clear_halt(libusb_device_handle *handle, unsigned char endpoint);
int libusb_control_transfer(libusb_device_handle *handle, unsigned char request_type, unsigned char request,
                            unsigned short value, unsigned short index, unsigned char *data,
                            unsigned short length, unsigned int timeout);
int libusb_bulk_transfer(libusb_device_handle *handle, unsigned char endpoint, unsigned char *data,
                         int length, int *transferred, unsigned int timeout);
int libusb_interrupt_transfer(libusb_device_handle *handle, unsigned char endpoint, unsigned char *data,
                              int length, int *transferred, unsigned int timeout);

int libusb_has_capability(unsigned int capability);
int libusb_kernel_driver_active(libusb_device_handle *handle, int interface_number);
int libusb_detach_kernel_driver(libusb_device_handle *handle, int interface_number);
int libusb_attach_kernel_driver(libusb_device_handle *handle, int interface_number);

struct libusb_transfer *libusb_alloc_transfer(int iso_packets);
void libusb_free_transfer(struct libusb_transfer *transfer);
int libusb_submit_transfer(struct libusb_transfer *transfer);
int libusb_cancel_transfer(struct libusb_transfer *transfer);
int libusb_handle_events_timeout_completed(libusb_context *ctx, struct timeval *timeout, int *completed);
int libusb_hotplug_register_callback(libusb_context *ctx, int events, int flags, int vendor, int product,
                                     int device_class, libusb_hotplug_callback_fn callback, void *user_data,
                                     int *callback_handle);
void libusb_hotplug_deregister_callback(libusb_context *ctx, int callback_handle);
