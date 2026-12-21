/* Native object storage and bounded encoder callbacks for upstream_probe.ct.
 * No object is created using a guessed layout or exposed to the safe bridge. */
#include <miniaudio.h>
#include <string.h>

static ma_context context;
static ma_device device;
static ma_decoder decoder;
static ma_encoder encoder;
static ma_data_converter converter;
static ma_node_graph graph;
static ma_biquad_node biquad;

ma_context *probe_context(void) { return &context; }
ma_device *probe_device(void) { return &device; }
ma_decoder *probe_decoder(void) { return &decoder; }
ma_encoder *probe_encoder(void) { return &encoder; }
ma_data_converter *probe_converter(void) { return &converter; }
ma_node_graph *probe_graph(void) { return &graph; }
ma_biquad_node *probe_biquad(void) { return &biquad; }

static unsigned char encoded[512];
static size_t cursor, length;

static ma_result write_bytes(ma_encoder *unused, const void *input, size_t count, size_t *written) {
    (void)unused;
    *written = 0;
    if (count > sizeof(encoded) - cursor) return MA_OUT_OF_RANGE;
    memcpy(encoded + cursor, input, count);
    cursor += count;
    if (cursor > length) length = cursor;
    *written = count;
    return MA_SUCCESS;
}

static ma_result seek_bytes(ma_encoder *unused, ma_int64 offset, ma_seek_origin origin) {
    (void)unused;
    size_t base;
    switch (origin) {
        case ma_seek_origin_start: base = 0; break;
        case ma_seek_origin_current: base = cursor; break;
        case ma_seek_origin_end: base = length; break;
        default: return MA_INVALID_ARGS;
    }
    if (offset < -(ma_int64)base || offset > (ma_int64)(length - base)) return MA_OUT_OF_RANGE;
    cursor = (size_t)((ma_int64)base + offset);
    return MA_SUCCESS;
}

ma_encoder_write_proc probe_writer(void) { return write_bytes; }
ma_encoder_seek_proc probe_seeker(void) { return seek_bytes; }
const unsigned char *probe_encoded_bytes(void) { return encoded; }
size_t probe_encoded_length(void) { return length; }
