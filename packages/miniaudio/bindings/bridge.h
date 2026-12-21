#ifndef CARROT_MINIAUDIO_BRIDGE_H
#define CARROT_MINIAUDIO_BRIDGE_H
#include <stddef.h>
#include <stdint.h>
#if defined(_WIN32) && defined(CMA_BUILD_SHARED)
#define CMA_EXPORT __declspec(dllexport)
#elif defined(__GNUC__)
#define CMA_EXPORT __attribute__((visibility("default")))
#else
#define CMA_EXPORT
#endif
typedef struct cma_player cma_player;
typedef struct cma_decoder cma_decoder;
typedef struct cma_capture cma_capture;
typedef struct cma_stream cma_stream;
CMA_EXPORT int32_t cma_abi(void);
CMA_EXPORT const char *cma_error(int32_t status);
CMA_EXPORT const char *cma_error_name(int32_t status);
CMA_EXPORT int32_t cma_decode_f32(const void *source, size_t source_size, uint32_t channels, uint32_t rate,
                                 float *output, uint64_t capacity_frames, uint64_t *read_frames);
/* An owned memory decoder. Only the opening call borrows source. */
CMA_EXPORT int32_t cma_decoder_open(const void *source, size_t source_size, uint32_t channels, uint32_t rate,
                                    cma_decoder **output);
CMA_EXPORT int32_t cma_decoder_read(cma_decoder *decoder, float *output, uint64_t capacity_frames,
                                    uint64_t *read_frames);
CMA_EXPORT int32_t cma_decoder_rewind(cma_decoder *decoder);
CMA_EXPORT void cma_decoder_close(cma_decoder *decoder);
CMA_EXPORT int32_t cma_encode_wav_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                     uint8_t *output, size_t capacity_bytes, size_t *written_bytes);
CMA_EXPORT int32_t cma_encode_flac_pcm16(const int16_t *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                        uint8_t *output, size_t capacity_bytes, size_t *written_bytes);
CMA_EXPORT int32_t cma_convert_f32(const float *pcm, uint64_t frames, uint32_t src_channels, uint32_t src_rate,
                                   float *output, uint64_t capacity_frames, uint32_t dst_channels, uint32_t dst_rate,
                                   uint64_t *written_frames);
CMA_EXPORT int32_t cma_filter_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                  float *output, uint8_t high_pass, double cutoff, double q);
CMA_EXPORT int32_t cma_play_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                               uint8_t null_backend, cma_player **output);
CMA_EXPORT uint64_t cma_frames_played(const cma_player *player);
CMA_EXPORT void cma_player_close(cma_player *player);
CMA_EXPORT int32_t cma_capture_start(uint32_t capacity_frames, uint32_t channels, uint32_t rate,
                                     uint8_t null_backend, cma_capture **output);
CMA_EXPORT int32_t cma_capture_read(cma_capture *capture, float *output, uint32_t capacity_frames,
                                    uint32_t *read_frames);
CMA_EXPORT uint64_t cma_capture_dropped(const cma_capture *capture);
CMA_EXPORT void cma_capture_close(cma_capture *capture);
/* One caller owns the stream and produces complete interleaved frames. */
CMA_EXPORT int32_t cma_stream_start(uint32_t capacity_frames, uint32_t channels, uint32_t rate,
                                    uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                    cma_stream **output);
/* Optional ABI-1 entry point. Projection: bits 0..3 input channels (1..8),
 * bits 4..6 zero-based source channel, bit 7 invert the f32 sign, other bits
 * zero. The stream produces mono. All queue counts still refer to complete
 * input frames. Initial storage is borrowed during the call only. */
CMA_EXPORT int32_t cma_stream_start_projected(uint32_t capacity_frames, uint32_t projection, uint32_t rate,
                                              uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                              cma_stream **output);
/* Optional ABI-1 routed start. Bits 0..3 select the input width (1..8), bits
 * 4..7 the output width (1..8), then one nibble per output in increasing
 * channel order: source index in bits 0..2, invert in bit 3. Unused bits are
 * zero. Queue counts are complete input frames, not output samples. */
CMA_EXPORT int32_t cma_stream_start_routed(uint32_t capacity_frames, uint64_t route, uint32_t rate,
                                           uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                           cma_stream **output);
CMA_EXPORT int32_t cma_stream_write(cma_stream *stream, const float *samples, uint32_t frames,
                                    uint32_t *written_frames);
CMA_EXPORT uint32_t cma_stream_queued(cma_stream *stream);
CMA_EXPORT uint64_t cma_stream_underrun(const cma_stream *stream);
CMA_EXPORT void cma_stream_close(cma_stream *stream);
/* Small stable ABI for a single-owner effect graph, no device. */
#define CMA_FX_LOW_PASS 1
#define CMA_FX_HIGH_PASS 2
#define CMA_FX_BAND_PASS 3
#define CMA_FX_NOTCH 4
#define CMA_FX_PEAK 5
#define CMA_FX_LOW_SHELF 6
#define CMA_FX_HIGH_SHELF 7
#define CMA_FX_DELAY 8
#define CMA_FX_SPLIT 9
#define CMA_FX_BIQUAD 10
#define CMA_FX_MAX 8
#define CMA_FX_MAX_ROUTES 17
typedef struct cma_effect_chain cma_effect_chain;
typedef struct cma_effect_spec {
    uint32_t kind, amount;
    double frequency, q, gain;
} cma_effect_spec;
typedef struct cma_effect_route {
    /* 0 is input, 1..node_count are nodes, node_count+1 is output. */
    uint32_t source, bus, destination;
    float gain;
} cma_effect_route;
CMA_EXPORT int32_t cma_effect_graph_open(uint32_t rate, uint32_t channels, const cma_effect_spec *specs,
                                         uint32_t node_count, const cma_effect_route *routes, uint32_t route_count,
                                         cma_effect_chain **output);
/* Additive coefficient table: a CMA_FX_BIQUAD node's amount is its index. */
typedef struct cma_biquad_spec {
    float b0, b1, b2, a1, a2; /* a0 is always 1. */
} cma_biquad_spec;
CMA_EXPORT int32_t cma_effect_graph_open_biquads(uint32_t rate, uint32_t channels,
                                                  const cma_effect_spec *specs, uint32_t node_count,
                                                  const cma_effect_route *routes, uint32_t route_count,
                                                  const cma_biquad_spec *biquads, uint32_t biquad_count,
                                                  cma_effect_chain **output);
CMA_EXPORT int32_t cma_effect_open(uint32_t rate, uint32_t channels, const cma_effect_spec *specs,
                                   uint32_t count, cma_effect_chain **output);
/* Synchronous: input and output are distinct complete interleaved buffers. */
CMA_EXPORT int32_t cma_effect_process(cma_effect_chain *chain, const float *input, float *output,
                                      uint64_t frames);
CMA_EXPORT void cma_effect_close(cma_effect_chain *chain);
#endif
