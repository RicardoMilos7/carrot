// Device callback and C storage details stay behind an explicit ABI. The
// third-party header is supplied by the builder and is not fetched at runtime.
#define MINIAUDIO_IMPLEMENTATION
#define MA_NO_MP3
#define MA_NO_ENGINE
#define MA_NO_RESOURCE_MANAGER
#include <miniaudio.h>
#include "../bindings/bridge.h"
#include <float.h>
#include <math.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>
#ifdef CMA_WITH_FLAC_ENCODER
#include <FLAC/stream_encoder.h>
#endif

#if MA_VERSION_MAJOR != 0 || MA_VERSION_MINOR != 11 || MA_VERSION_REVISION != 23
#error "Carrot's miniaudio bridge requires miniaudio 0.11.23"
#endif

#ifdef CMA_TEST_LIFETIMES
#include "../tests/lifetime_hooks.h"
#endif

enum { CMA_LIMIT = 8388608 };

_Static_assert(sizeof(float) == sizeof(uint32_t) && FLT_RADIX == 2 && FLT_MANT_DIG == 24 &&
               FLT_MAX_EXP == 128, "The miniaudio bridge uses binary32 PCM");

static int cma_format_ok(uint32_t channels, uint32_t rate) {
    return channels >= 1 && channels <= 8 && rate >= 8000 && rate <= 192000;
}

CMA_EXPORT int32_t cma_abi(void) { return 1; }

CMA_EXPORT const char *cma_error(int32_t status) {
    return ma_result_description((ma_result)status);
}

CMA_EXPORT const char *cma_error_name(int32_t status) {
    // Enumerators from the pinned miniaudio 0.11.23 ma_result declaration.
#define CMA_NAME(symbol) case symbol: return #symbol
    switch (status) {
        CMA_NAME(MA_SUCCESS);
        CMA_NAME(MA_ERROR);
        CMA_NAME(MA_INVALID_ARGS);
        CMA_NAME(MA_INVALID_OPERATION);
        CMA_NAME(MA_OUT_OF_MEMORY);
        CMA_NAME(MA_OUT_OF_RANGE);
        CMA_NAME(MA_ACCESS_DENIED);
        CMA_NAME(MA_DOES_NOT_EXIST);
        CMA_NAME(MA_ALREADY_EXISTS);
        CMA_NAME(MA_TOO_MANY_OPEN_FILES);
        CMA_NAME(MA_INVALID_FILE);
        CMA_NAME(MA_TOO_BIG);
        CMA_NAME(MA_PATH_TOO_LONG);
        CMA_NAME(MA_NAME_TOO_LONG);
        CMA_NAME(MA_NOT_DIRECTORY);
        CMA_NAME(MA_IS_DIRECTORY);
        CMA_NAME(MA_DIRECTORY_NOT_EMPTY);
        CMA_NAME(MA_AT_END);
        CMA_NAME(MA_NO_SPACE);
        CMA_NAME(MA_BUSY);
        CMA_NAME(MA_IO_ERROR);
        CMA_NAME(MA_INTERRUPT);
        CMA_NAME(MA_UNAVAILABLE);
        CMA_NAME(MA_ALREADY_IN_USE);
        CMA_NAME(MA_BAD_ADDRESS);
        CMA_NAME(MA_BAD_SEEK);
        CMA_NAME(MA_BAD_PIPE);
        CMA_NAME(MA_DEADLOCK);
        CMA_NAME(MA_TOO_MANY_LINKS);
        CMA_NAME(MA_NOT_IMPLEMENTED);
        CMA_NAME(MA_NO_MESSAGE);
        CMA_NAME(MA_BAD_MESSAGE);
        CMA_NAME(MA_NO_DATA_AVAILABLE);
        CMA_NAME(MA_INVALID_DATA);
        CMA_NAME(MA_TIMEOUT);
        CMA_NAME(MA_NO_NETWORK);
        CMA_NAME(MA_NOT_UNIQUE);
        CMA_NAME(MA_NOT_SOCKET);
        CMA_NAME(MA_NO_ADDRESS);
        CMA_NAME(MA_BAD_PROTOCOL);
        CMA_NAME(MA_PROTOCOL_UNAVAILABLE);
        CMA_NAME(MA_PROTOCOL_NOT_SUPPORTED);
        CMA_NAME(MA_PROTOCOL_FAMILY_NOT_SUPPORTED);
        CMA_NAME(MA_ADDRESS_FAMILY_NOT_SUPPORTED);
        CMA_NAME(MA_SOCKET_NOT_SUPPORTED);
        CMA_NAME(MA_CONNECTION_RESET);
        CMA_NAME(MA_ALREADY_CONNECTED);
        CMA_NAME(MA_NOT_CONNECTED);
        CMA_NAME(MA_CONNECTION_REFUSED);
        CMA_NAME(MA_NO_HOST);
        CMA_NAME(MA_IN_PROGRESS);
        CMA_NAME(MA_CANCELLED);
        CMA_NAME(MA_MEMORY_ALREADY_MAPPED);
        CMA_NAME(MA_CRC_MISMATCH);
        CMA_NAME(MA_FORMAT_NOT_SUPPORTED);
        CMA_NAME(MA_DEVICE_TYPE_NOT_SUPPORTED);
        CMA_NAME(MA_SHARE_MODE_NOT_SUPPORTED);
        CMA_NAME(MA_NO_BACKEND);
        CMA_NAME(MA_NO_DEVICE);
        CMA_NAME(MA_API_NOT_FOUND);
        CMA_NAME(MA_INVALID_DEVICE_CONFIG);
        CMA_NAME(MA_LOOP);
        CMA_NAME(MA_BACKEND_NOT_ENABLED);
        CMA_NAME(MA_DEVICE_NOT_INITIALIZED);
        CMA_NAME(MA_DEVICE_ALREADY_INITIALIZED);
        CMA_NAME(MA_DEVICE_NOT_STARTED);
        CMA_NAME(MA_DEVICE_NOT_STOPPED);
        CMA_NAME(MA_FAILED_TO_INIT_BACKEND);
        CMA_NAME(MA_FAILED_TO_OPEN_BACKEND_DEVICE);
        CMA_NAME(MA_FAILED_TO_START_BACKEND_DEVICE);
        CMA_NAME(MA_FAILED_TO_STOP_BACKEND_DEVICE);
    default: return "MA_UNKNOWN_RESULT";
    }
#undef CMA_NAME
}

CMA_EXPORT int32_t cma_decode_f32(const void *source, size_t source_size, uint32_t channels, uint32_t rate,
                                 float *output, uint64_t capacity_frames, uint64_t *read_frames) {
    if (!source || !source_size || source_size > CMA_LIMIT || !output || !read_frames ||
        !cma_format_ok(channels, rate) || capacity_frames == 0 || capacity_frames > CMA_LIMIT / channels) {
        return MA_INVALID_ARGS;
    }

    *read_frames = 0;
    ma_decoder_config config = ma_decoder_config_init(ma_format_f32, channels, rate);
    ma_decoder decoder;
    ma_result result = ma_decoder_init_memory(source, source_size, &config, &decoder);
    if (result != MA_SUCCESS) return result;

    ma_uint64 got = 0;
    result = ma_decoder_read_pcm_frames(&decoder, output, capacity_frames, &got);
    if (result == MA_AT_END) result = MA_SUCCESS;
    if (result == MA_SUCCESS && got == capacity_frames) {
        float probe[8] = {0};
        ma_uint64 extra = 0;
        ma_result more = ma_decoder_read_pcm_frames(&decoder, probe, 1, &extra);
        if (extra != 0) result = MA_OUT_OF_RANGE;
        else if (more != MA_SUCCESS && more != MA_AT_END) result = more;
    }
    ma_decoder_uninit(&decoder);
    if (result == MA_SUCCESS) *read_frames = got;
    return result;
}

struct cma_decoder {
    ma_decoder native;
    uint32_t channels;
};

CMA_EXPORT int32_t cma_decoder_open(const void *source, size_t source_size, uint32_t channels, uint32_t rate,
                                    cma_decoder **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    if (!source || !source_size || source_size > CMA_LIMIT || !cma_format_ok(channels, rate)) return MA_INVALID_ARGS;

    // The miniaudio memory reader borrows the compressed bytes until uninit.
    // Keep them next to the handle so neither moving nor dropping the caller's
    // buffer can invalidate the reader; just one owned bridge allocation.
    cma_decoder *decoder = malloc(sizeof(*decoder) + source_size);
    if (!decoder) return MA_OUT_OF_MEMORY;
    void *bytes = decoder + 1;
    memcpy(bytes, source, source_size);
    decoder->channels = channels;
    ma_decoder_config config = ma_decoder_config_init(ma_format_f32, channels, rate);
    const ma_result result = ma_decoder_init_memory(bytes, source_size, &config, &decoder->native);
    if (result != MA_SUCCESS) {
        free(decoder);
        return result;
    }
    *output = decoder;
    return MA_SUCCESS;
}

CMA_EXPORT int32_t cma_decoder_read(cma_decoder *decoder, float *output, uint64_t capacity_frames,
                                    uint64_t *read_frames) {
    if (!read_frames) return MA_INVALID_ARGS;
    *read_frames = 0;
    if (!decoder || !output || capacity_frames == 0 || capacity_frames > CMA_LIMIT / decoder->channels) {
        return MA_INVALID_ARGS;
    }
    ma_uint64 got = 0;
    const ma_result result = ma_decoder_read_pcm_frames(&decoder->native, output, capacity_frames, &got);
    if (result != MA_SUCCESS && result != MA_AT_END) return result;
    if (got > capacity_frames) return MA_OUT_OF_RANGE;
    // Public PCM never reports non-finite values as a successful read.
    const size_t count = (size_t)got * decoder->channels;
    for (size_t i = 0; i < count; ++i) {
        if (!isfinite(output[i])) return MA_INVALID_DATA;
    }
    *read_frames = got;
    return MA_SUCCESS;
}

CMA_EXPORT int32_t cma_decoder_rewind(cma_decoder *decoder) {
    if (!decoder) return MA_INVALID_ARGS;
    // Seeking to the start is well-defined even when output is resampled.
    // miniaudio also resets its converter before reading from the new cursor.
    return ma_decoder_seek_to_pcm_frame(&decoder->native, 0);
}

CMA_EXPORT void cma_decoder_close(cma_decoder *decoder) {
    if (!decoder) return;
    ma_decoder_uninit(&decoder->native);
    free(decoder);
}

typedef struct {
    uint8_t *bytes;
    size_t cursor, size, capacity;
    ma_result failure;
} cma_buffer;

static ma_result cma_encoder_write(ma_encoder *encoder, const void *input, size_t count, size_t *written) {
    cma_buffer *buf = encoder->pUserData;
    *written = 0;
    if (count > buf->capacity - buf->cursor) {
        buf->failure = MA_OUT_OF_RANGE;
        return buf->failure;
    }
    memcpy(buf->bytes + buf->cursor, input, count);
    buf->cursor += count;
    if (buf->size < buf->cursor) buf->size = buf->cursor;
    *written = count;
    return MA_SUCCESS;
}

static ma_result cma_encoder_seek(ma_encoder *encoder, ma_int64 offset, ma_seek_origin origin) {
    cma_buffer *buf = encoder->pUserData;
    ma_int64 base;
    switch (origin) {
        case ma_seek_origin_start: base = 0; break;
        case ma_seek_origin_current: base = (ma_int64)buf->cursor; break;
        case ma_seek_origin_end: base = (ma_int64)buf->size; break;
        default: buf->failure = MA_INVALID_ARGS; return buf->failure;
    }
    if (offset < -base || offset > (ma_int64)buf->size - base) {
        buf->failure = MA_OUT_OF_RANGE;
        return buf->failure;
    }
    buf->cursor = (size_t)(base + offset);
    return MA_SUCCESS;
}

CMA_EXPORT int32_t cma_encode_wav_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                     uint8_t *output, size_t capacity_bytes, size_t *written_bytes) {
    if (!pcm || !output || !written_bytes || !cma_format_ok(channels, rate) ||
        frames == 0 || frames > CMA_LIMIT / channels || capacity_bytes > (size_t)CMA_LIMIT * sizeof(float) + 256) {
        return MA_INVALID_ARGS;
    }
    *written_bytes = 0;
    cma_buffer output_buffer = {output, 0, 0, capacity_bytes, MA_SUCCESS};
    ma_encoder_config config = ma_encoder_config_init(ma_encoding_format_wav, ma_format_f32, channels, rate);
    ma_encoder encoder;
    ma_result result = ma_encoder_init(cma_encoder_write, cma_encoder_seek, &output_buffer, &config, &encoder);
    if (result != MA_SUCCESS) return result;

    ma_uint64 written_frames = 0;
    result = ma_encoder_write_pcm_frames(&encoder, pcm, frames, &written_frames);
    ma_encoder_uninit(&encoder);
    if (result == MA_SUCCESS && output_buffer.failure != MA_SUCCESS) result = output_buffer.failure;
    if (result == MA_SUCCESS && written_frames != frames) result = MA_IO_ERROR;
    if (result == MA_SUCCESS) *written_bytes = output_buffer.size;
    return result;
}

#ifdef CMA_WITH_FLAC_ENCODER
static FLAC__StreamEncoderWriteStatus cma_flac_write(const FLAC__StreamEncoder *encoder,
        const FLAC__byte bytes[], size_t count, uint32_t samples, uint32_t frame, void *client) {
    (void)encoder;
    (void)samples;
    (void)frame;
    cma_buffer *buf = client;
    if (buf->failure != MA_SUCCESS) return FLAC__STREAM_ENCODER_WRITE_STATUS_FATAL_ERROR;
    if (count > buf->capacity - buf->cursor) {
        buf->failure = MA_OUT_OF_RANGE;
        return FLAC__STREAM_ENCODER_WRITE_STATUS_FATAL_ERROR;
    }
    if (count != 0) memcpy(buf->bytes + buf->cursor, bytes, count);
    buf->cursor += count;
    if (buf->cursor > buf->size) buf->size = buf->cursor;
    return FLAC__STREAM_ENCODER_WRITE_STATUS_OK;
}

// FLAC finalization rewrites STREAMINFO. It may only seek within already
// written bytes; unlike cursor, size retains the complete output length.
static FLAC__StreamEncoderSeekStatus cma_flac_seek(const FLAC__StreamEncoder *encoder,
        FLAC__uint64 absolute_offset, void *client) {
    (void)encoder;
    cma_buffer *buf = client;
    if (buf->failure != MA_SUCCESS) return FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR;
    if (absolute_offset > buf->size) {
        buf->failure = MA_OUT_OF_RANGE;
        return FLAC__STREAM_ENCODER_SEEK_STATUS_ERROR;
    }
    buf->cursor = (size_t)absolute_offset;
    return FLAC__STREAM_ENCODER_SEEK_STATUS_OK;
}

static FLAC__StreamEncoderTellStatus cma_flac_tell(const FLAC__StreamEncoder *encoder,
        FLAC__uint64 *absolute_offset, void *client) {
    (void)encoder;
    const cma_buffer *buf = client;
    if (buf->failure != MA_SUCCESS) return FLAC__STREAM_ENCODER_TELL_STATUS_ERROR;
    *absolute_offset = buf->cursor;
    return FLAC__STREAM_ENCODER_TELL_STATUS_OK;
}
#endif

CMA_EXPORT int32_t cma_encode_flac_pcm16(const int16_t *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                        uint8_t *output, size_t capacity_bytes, size_t *written_bytes) {
    if (!pcm || !output || !written_bytes || !cma_format_ok(channels, rate) || frames == 0 ||
        frames > CMA_LIMIT / channels || capacity_bytes > (size_t)CMA_LIMIT * sizeof(int32_t) + 16384) {
        return MA_INVALID_ARGS;
    }
    *written_bytes = 0;
#ifdef CMA_WITH_FLAC_ENCODER
    cma_buffer buffer = {output, 0, 0, capacity_bytes, MA_SUCCESS};
    FLAC__StreamEncoder *encoder = FLAC__stream_encoder_new();
    if (!encoder) return MA_OUT_OF_MEMORY;

    ma_result result = MA_ERROR;
    if (!FLAC__stream_encoder_set_channels(encoder, channels) ||
        !FLAC__stream_encoder_set_bits_per_sample(encoder, 16) ||
        !FLAC__stream_encoder_set_sample_rate(encoder, rate) ||
        !FLAC__stream_encoder_set_compression_level(encoder, 5) ||
        !FLAC__stream_encoder_set_total_samples_estimate(encoder, frames)) goto dispose;
    if (FLAC__stream_encoder_init_stream(encoder, cma_flac_write, cma_flac_seek, cma_flac_tell, NULL, &buffer)
        != FLAC__STREAM_ENCODER_INIT_STATUS_OK) goto dispose;

    int32_t converted[1024 * 8];
    uint64_t done = 0;
    while (done < frames) {
        uint32_t count = (frames - done < 1024) ? (uint32_t)(frames - done) : 1024;
        for (size_t i = 0; i < (size_t)count * channels; ++i) {
            converted[i] = pcm[(size_t)done * channels + i];
        }
        if (!FLAC__stream_encoder_process_interleaved(encoder, converted, count)) goto finish_error;
        done += count;
    }
    if (FLAC__stream_encoder_finish(encoder) && buffer.failure == MA_SUCCESS) {
        *written_bytes = buffer.size;
        result = MA_SUCCESS;
    }
    goto dispose;

finish_error:
    (void)FLAC__stream_encoder_finish(encoder);
dispose:
    FLAC__stream_encoder_delete(encoder);
    return buffer.failure != MA_SUCCESS ? buffer.failure : result;
#else
    return MA_NOT_IMPLEMENTED;
#endif
}

CMA_EXPORT int32_t cma_convert_f32(const float *pcm, uint64_t frames, uint32_t src_channels, uint32_t src_rate,
                                   float *output, uint64_t capacity_frames, uint32_t dst_channels, uint32_t dst_rate,
                                   uint64_t *written_frames) {
    if (!written_frames) return MA_INVALID_ARGS;
    *written_frames = 0;
    if (!pcm || !output || !cma_format_ok(src_channels, src_rate) || !cma_format_ok(dst_channels, dst_rate) ||
        frames == 0 || frames > CMA_LIMIT / src_channels ||
        capacity_frames == 0 || capacity_frames > CMA_LIMIT / dst_channels) return MA_INVALID_ARGS;
    ma_data_converter_config config = ma_data_converter_config_init(
        ma_format_f32, ma_format_f32, src_channels, dst_channels, src_rate, dst_rate);
    ma_data_converter converter;
    ma_result result = ma_data_converter_init(&config, NULL, &converter);
    if (result != MA_SUCCESS) return result;

    ma_uint64 predicted = 0;
    result = ma_data_converter_get_expected_output_frame_count(&converter, frames, &predicted);
    if (result == MA_SUCCESS && predicted > capacity_frames) result = MA_OUT_OF_RANGE;
    if (result == MA_SUCCESS && predicted != 0) {
        ma_uint64 consumed = frames;
        ma_uint64 emitted = predicted;
        result = ma_data_converter_process_pcm_frames(&converter, pcm, &consumed, output, &emitted);
        if (result == MA_SUCCESS) {
            if (emitted != predicted || consumed > frames) result = MA_ERROR;
            else *written_frames = emitted;
        }
    }
    ma_data_converter_uninit(&converter, NULL);
    return result;
}

CMA_EXPORT int32_t cma_filter_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                                  float *output, uint8_t high_pass, double cutoff, double q) {
    if (!pcm || !output || !cma_format_ok(channels, rate) || frames == 0 || frames > CMA_LIMIT / channels ||
        high_pass > 1 || !(cutoff > 0.0 && cutoff < rate / 2.0) || !(q >= 0.01 && q <= 20.0)) {
        return MA_INVALID_ARGS;
    }

    if (high_pass) {
        ma_hpf2_config config = ma_hpf2_config_init(ma_format_f32, channels, rate, cutoff, q);
        ma_hpf2 filter;
        ma_result result = ma_hpf2_init(&config, NULL, &filter);
        if (result != MA_SUCCESS) return result;
        result = ma_hpf2_process_pcm_frames(&filter, output, pcm, frames);
        ma_hpf2_uninit(&filter, NULL);
        return result;
    }

    ma_lpf2_config config = ma_lpf2_config_init(ma_format_f32, channels, rate, cutoff, q);
    ma_lpf2 filter;
    ma_result result = ma_lpf2_init(&config, NULL, &filter);
    if (result != MA_SUCCESS) return result;
    result = ma_lpf2_process_pcm_frames(&filter, output, pcm, frames);
    ma_lpf2_uninit(&filter, NULL);
    return result;
}

struct cma_player {
    ma_context context;
    ma_device device;
    float *pcm;
    size_t frames;
    unsigned channels;
    _Atomic size_t cursor;
};

static void cma_play_buffer(ma_device *device, void *output, const void *input, ma_uint32 frames) {
    (void)input;
    cma_player *player = device->pUserData;
    size_t cursor = atomic_load_explicit(&player->cursor, memory_order_relaxed);
    size_t remaining = player->frames - cursor;
    size_t read = remaining < frames ? remaining : frames;
    size_t copied = read * player->channels;
    float *dest = output;
    memcpy(dest, player->pcm + cursor * player->channels, copied * sizeof(float));
    memset(dest + copied, 0, ((size_t)frames * player->channels - copied) * sizeof(float));
    atomic_store_explicit(&player->cursor, cursor + read, memory_order_relaxed);
}

CMA_EXPORT int32_t cma_play_f32(const float *pcm, uint64_t frames, uint32_t channels, uint32_t rate,
                               uint8_t null_backend, cma_player **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    if (!pcm || !cma_format_ok(channels, rate) || frames == 0 || frames > CMA_LIMIT / channels) return MA_INVALID_ARGS;

    cma_player *player = calloc(1, sizeof(*player));
    if (!player) return MA_OUT_OF_MEMORY;
    atomic_init(&player->cursor, 0);
    if (!atomic_is_lock_free(&player->cursor)) {
        free(player);
        return MA_NOT_IMPLEMENTED;
    }
    size_t size = (size_t)frames * channels * sizeof(float);
    player->pcm = malloc(size);
    if (!player->pcm) {
        free(player);
        return MA_OUT_OF_MEMORY;
    }
    memcpy(player->pcm, pcm, size);
    player->frames = (size_t)frames;
    player->channels = channels;

    ma_backend backend = ma_backend_null;
    ma_result result = ma_context_init(null_backend ? &backend : NULL, null_backend ? 1 : 0, NULL, &player->context);
    if (result != MA_SUCCESS) goto free_pcm;
    ma_device_config config = ma_device_config_init(ma_device_type_playback);
    config.playback.format = ma_format_f32;
    config.playback.channels = channels;
    config.sampleRate = rate;
    config.pUserData = player;
    config.dataCallback = cma_play_buffer;
    result = ma_device_init(&player->context, &config, &player->device);
    if (result != MA_SUCCESS) goto close_context;
    result = ma_device_start(&player->device);
    if (result != MA_SUCCESS) goto close_device;
    *output = player;
    return MA_SUCCESS;

close_device:
    ma_device_uninit(&player->device);
close_context:
    ma_context_uninit(&player->context);
free_pcm:
    free(player->pcm);
    free(player);
    return result;
}

CMA_EXPORT uint64_t cma_frames_played(const cma_player *player) {
    return player ? atomic_load_explicit(&player->cursor, memory_order_relaxed) : 0;
}

CMA_EXPORT void cma_player_close(cma_player *player) {
    if (!player) return;
    ma_device_uninit(&player->device);
    ma_context_uninit(&player->context);
    free(player->pcm);
    free(player);
}

struct cma_capture {
    ma_context context;
    ma_device device;
    ma_pcm_rb ring;
    unsigned channels;
    _Atomic uint64_t dropped;
};

static void cma_capture_write(cma_capture *capture, const float *input, ma_uint32 frames) {
    ma_uint32 wrote = 0;
    // The acquired span stops at the physical end of the ring. At most two
    // spans cover its tail and head, even if the consumer drains concurrently.
    if (input) {
        for (unsigned span = 0; span < 2 && wrote < frames; ++span) {
            ma_uint32 count = frames - wrote;
            void *output = NULL;
            if (ma_pcm_rb_acquire_write(&capture->ring, &count, &output) != MA_SUCCESS || count == 0) break;
            memcpy(output, input + (size_t)wrote * capture->channels,
                   (size_t)count * capture->channels * sizeof(float));
            if (ma_pcm_rb_commit_write(&capture->ring, count) != MA_SUCCESS) break;
            wrote += count;
        }
    }
    if (wrote != frames) {
        atomic_fetch_add_explicit(&capture->dropped, frames - wrote, memory_order_relaxed);
    }
}

static void cma_capture_buffer(ma_device *device, void *output, const void *input, ma_uint32 frames) {
    (void)output;
    cma_capture_write(device->pUserData, input, frames);
}

CMA_EXPORT int32_t cma_capture_start(uint32_t capacity_frames, uint32_t channels, uint32_t rate,
                                     uint8_t null_backend, cma_capture **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    if (!cma_format_ok(channels, rate) || capacity_frames == 0 || capacity_frames > CMA_LIMIT / channels) {
        return MA_INVALID_ARGS;
    }

    cma_capture *capture = calloc(1, sizeof(*capture));
    if (!capture) return MA_OUT_OF_MEMORY;
    capture->channels = channels;
    atomic_init(&capture->dropped, 0);
    if (!atomic_is_lock_free(&capture->dropped)) {
        free(capture);
        return MA_NOT_IMPLEMENTED;
    }
    ma_result result = ma_pcm_rb_init(ma_format_f32, channels, capacity_frames, NULL, NULL, &capture->ring);
    if (result != MA_SUCCESS) goto free_capture;
    ma_backend backend = ma_backend_null;
    result = ma_context_init(null_backend ? &backend : NULL, null_backend ? 1 : 0, NULL, &capture->context);
    if (result != MA_SUCCESS) goto close_ring;
    if (!null_backend && capture->context.backend == ma_backend_null) {
        result = MA_NO_BACKEND;
        goto close_context;
    }
    ma_device_config config = ma_device_config_init(ma_device_type_capture);
    config.capture.format = ma_format_f32;
    config.capture.channels = channels;
    config.sampleRate = rate;
    config.pUserData = capture;
    config.dataCallback = cma_capture_buffer;
    result = ma_device_init(&capture->context, &config, &capture->device);
    if (result != MA_SUCCESS) goto close_context;
    result = ma_device_start(&capture->device);
    if (result != MA_SUCCESS) goto close_device;
    *output = capture;
    return MA_SUCCESS;

close_device:
    ma_device_uninit(&capture->device);
close_context:
    ma_context_uninit(&capture->context);
close_ring:
    ma_pcm_rb_uninit(&capture->ring);
free_capture:
    free(capture);
    return result;
}

CMA_EXPORT int32_t cma_capture_read(cma_capture *capture, float *output, uint32_t capacity_frames,
                                    uint32_t *read_frames) {
    if (!capture || !read_frames || (capacity_frames && !output) || capacity_frames > CMA_LIMIT / capture->channels) {
        return MA_INVALID_ARGS;
    }
    *read_frames = 0;
    ma_uint32 available = ma_pcm_rb_available_read(&capture->ring);
    if (capacity_frames > available) capacity_frames = available;
    while (*read_frames < capacity_frames) {
        ma_uint32 count = capacity_frames - *read_frames;
        void *input = NULL;
        ma_result result = ma_pcm_rb_acquire_read(&capture->ring, &count, &input);
        if (result != MA_SUCCESS) return result;
        if (count == 0) break;
        memcpy(output + (size_t)*read_frames * capture->channels, input,
               (size_t)count * capture->channels * sizeof(float));
        result = ma_pcm_rb_commit_read(&capture->ring, count);
        if (result != MA_SUCCESS) return result;
        *read_frames += count;
    }
    return MA_SUCCESS;
}

CMA_EXPORT uint64_t cma_capture_dropped(const cma_capture *capture) {
    return capture ? atomic_load_explicit(&capture->dropped, memory_order_relaxed) : 0;
}

CMA_EXPORT void cma_capture_close(cma_capture *capture) {
    if (!capture) return;
    ma_device_uninit(&capture->device); // Joins callback use before freeing the ring.
    ma_context_uninit(&capture->context);
    ma_pcm_rb_uninit(&capture->ring);
    free(capture);
}

struct cma_stream {
    ma_context context;
    ma_device device;
    ma_pcm_rb ring;
    unsigned channels;
    uint32_t output_channels;
    uint32_t routing;
    _Atomic uint64_t underrun;
};

CMA_EXPORT int32_t cma_stream_write(cma_stream *stream, const float *samples, uint32_t frames,
                                    uint32_t *written_frames) {
    if (!written_frames) return MA_INVALID_ARGS;
    *written_frames = 0;
    if (!stream || (frames && !samples) || frames > CMA_LIMIT / stream->channels) return MA_INVALID_ARGS;
    ma_uint32 space = ma_pcm_rb_available_write(&stream->ring);
    if (frames > space) frames = space;

    // Take no more than the free space sampled on entry. Only the producer
    // moves the write cursor, so its physical tail and head cover this write.
    for (unsigned span = 0; span < 2 && *written_frames < frames; ++span) {
        ma_uint32 count = frames - *written_frames;
        void *dest = NULL;
        ma_result result = ma_pcm_rb_acquire_write(&stream->ring, &count, &dest);
        if (result != MA_SUCCESS) return result;
        if (count == 0) break;
        memcpy(dest, samples + (size_t)*written_frames * stream->channels,
               (size_t)count * stream->channels * sizeof(float));
        result = ma_pcm_rb_commit_write(&stream->ring, count);
        if (result != MA_SUCCESS) return result;
        *written_frames += count;
    }
    return MA_SUCCESS;
}

static inline void cma_route_sample(float *output, const float *input, uint32_t sign) {
    uint32_t bits;
    memcpy(&bits, input, sizeof(bits));
    bits ^= sign;
    memcpy(output, &bits, sizeof(bits));
}

static inline void cma_stream_render_mode(cma_stream *stream, float *output, ma_uint32 frames,
                                          int projected) {
    const unsigned output_channels = projected ? stream->output_channels : stream->channels;
    const int select_bits = projected && (stream->channels != 1 || output_channels != 1 || stream->routing != 0);
    ma_uint32 copied = 0;
    ma_uint32 count_available = ma_pcm_rb_available_read(&stream->ring);
    if (count_available > frames) count_available = frames;
    for (unsigned span = 0; span < 2 && copied < count_available; ++span) {
        ma_uint32 count = count_available - copied;
        void *src = NULL;
        if (ma_pcm_rb_acquire_read(&stream->ring, &count, &src) != MA_SUCCESS || count == 0) break;
        if (select_bits && output_channels == 1) {
            const float *input = (const float *)src + (stream->routing & 7u);
            const uint32_t sign = (stream->routing & 8u) << 28;
            for (ma_uint32 i = 0; i < count; ++i) {
                cma_route_sample(output + copied + i, input + (size_t)i * stream->channels, sign);
            }
        } else if (select_bits) {
            // Operate on the stored bits, including signed zero; never evaluate
            // a floating operation or enter Carrot from the device callback.
            const float *input = src;
            for (ma_uint32 i = 0; i < count; ++i) {
                const float *frame = input + (size_t)i * stream->channels;
                float *out = output + ((size_t)copied + i) * output_channels;
                uint32_t routing = stream->routing;
                for (uint32_t channel = 0; channel < output_channels; ++channel, routing >>= 4) {
                    cma_route_sample(out + channel, frame + (routing & 7u), (routing & 8u) << 28);
                }
            }
        } else {
            memcpy(output + (size_t)copied * output_channels, src,
                   (size_t)count * output_channels * sizeof(float));
        }
        if (ma_pcm_rb_commit_read(&stream->ring, count) != MA_SUCCESS) break;
        copied += count;
    }
    if (copied < frames) {
        memset(output + (size_t)copied * output_channels, 0,
               (size_t)(frames - copied) * output_channels * sizeof(float));
        atomic_fetch_add_explicit(&stream->underrun, frames - copied, memory_order_relaxed);
    }
}

static void cma_stream_render(cma_stream *stream, float *output, ma_uint32 frames) {
    cma_stream_render_mode(stream, output, frames, 0);
}

static void cma_stream_callback(ma_device *device, void *output, const void *input, ma_uint32 frames) {
    (void)input;
    cma_stream_render(device->pUserData, output, frames);
}

static void cma_stream_projected_callback(ma_device *device, void *output, const void *input, ma_uint32 frames) {
    (void)input;
    cma_stream_render_mode(device->pUserData, output, frames, 1);
}

typedef struct {
    ma_device_data_proc callback;
    uint32_t channels;
    uint32_t routing;
} cma_stream_output;

static int32_t cma_stream_begin(uint32_t capacity_frames, uint32_t channels, uint32_t rate,
                                uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                cma_stream_output playback, cma_stream **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    if (!cma_format_ok(channels, rate) || capacity_frames == 0 || capacity_frames > CMA_LIMIT / channels ||
        initial_frames > capacity_frames || (initial_frames && !initial)) return MA_INVALID_ARGS;

    cma_stream *stream = calloc(1, sizeof(*stream));
    if (!stream) return MA_OUT_OF_MEMORY;
    stream->channels = channels;
    stream->output_channels = playback.channels;
    stream->routing = playback.routing;
    atomic_init(&stream->underrun, 0);
    if (!atomic_is_lock_free(&stream->underrun)) {
        free(stream);
        return MA_NOT_IMPLEMENTED;
    }
    ma_result result = ma_pcm_rb_init(ma_format_f32, channels, capacity_frames, NULL, NULL, &stream->ring);
    if (result != MA_SUCCESS) goto free_stream;
    if (initial_frames != 0) {
        uint32_t written = 0;
        result = cma_stream_write(stream, initial, initial_frames, &written);
        if (result != MA_SUCCESS) goto close_ring;
        if (written != initial_frames) {
            result = MA_ERROR;
            goto close_ring;
        }
    }

    ma_backend backend = ma_backend_null;
    result = ma_context_init(null_backend ? &backend : NULL, null_backend ? 1 : 0, NULL, &stream->context);
    if (result != MA_SUCCESS) goto close_ring;
    if (!null_backend && stream->context.backend == ma_backend_null) {
        result = MA_NO_BACKEND;
        goto close_context;
    }
    ma_device_config config = ma_device_config_init(ma_device_type_playback);
    config.playback.format = ma_format_f32;
    config.playback.channels = playback.channels;
    config.sampleRate = rate;
    // The callback overwrites every output sample, including the silent tail.
    config.noPreSilencedOutputBuffer = MA_TRUE;
    config.pUserData = stream;
    config.dataCallback = playback.callback;
    result = ma_device_init(&stream->context, &config, &stream->device);
    if (result != MA_SUCCESS) goto close_context;
    result = ma_device_start(&stream->device);
    if (result != MA_SUCCESS) goto close_device;
    *output = stream;
    return MA_SUCCESS;

close_device:
    ma_device_uninit(&stream->device);
close_context:
    ma_context_uninit(&stream->context);
close_ring:
    ma_pcm_rb_uninit(&stream->ring);
free_stream:
    free(stream);
    return result;
}

CMA_EXPORT int32_t cma_stream_start(uint32_t capacity_frames, uint32_t channels, uint32_t rate,
                                    uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                    cma_stream **output) {
    const cma_stream_output playback = {cma_stream_callback, channels, 0};
    return cma_stream_begin(capacity_frames, channels, rate, null_backend, initial, initial_frames, playback, output);
}

static int cma_stream_unpack_projection(uint32_t projection, uint32_t *input_channels,
                                        cma_stream_output *playback) {
    const uint32_t channels = projection & 15u;
    const uint32_t channel = (projection >> 4) & 7u;
    if (projection > 255u || channels < 1u || channels > 8u || channel >= channels) return 0;
    *input_channels = channels;
    *playback = (cma_stream_output){cma_stream_projected_callback, 1, projection >> 4};
    return 1;
}

CMA_EXPORT int32_t cma_stream_start_projected(uint32_t capacity_frames, uint32_t projection, uint32_t rate,
                                              uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                              cma_stream **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    uint32_t channels;
    cma_stream_output playback;
    if (null_backend > 1u || !cma_stream_unpack_projection(projection, &channels, &playback)) return MA_INVALID_ARGS;
    return cma_stream_begin(capacity_frames, channels, rate, null_backend, initial, initial_frames, playback, output);
}

static int cma_stream_unpack_route(uint64_t route, uint32_t *input_channels, cma_stream_output *playback) {
    const uint32_t inputs = route & 15u;
    const uint32_t outputs = (route >> 4) & 15u;
    if (inputs < 1u || inputs > 8u || outputs < 1u || outputs > 8u) return 0;
    // Keep this check wide, including for eight outputs: the top 24 bits
    // are always reserved, and unused nibbles must also be zero.
    if (route >> (8u + outputs * 4u)) return 0;
    const uint32_t routing = (uint32_t)(route >> 8);
    uint32_t remaining = routing;
    for (uint32_t i = 0; i < outputs; ++i, remaining >>= 4) {
        if ((remaining & 7u) >= inputs) return 0;
    }
    // An identity route uses the original direct-copy callback.
    const uint32_t identity = UINT32_C(0x76543210);
    const uint32_t active = UINT32_MAX >> ((8u - outputs) * 4u);
    const ma_device_data_proc callback = inputs == outputs && (identity & active) == routing
        ? cma_stream_callback : cma_stream_projected_callback;
    *input_channels = inputs;
    *playback = (cma_stream_output){callback, outputs, routing};
    return 1;
}

CMA_EXPORT int32_t cma_stream_start_routed(uint32_t capacity_frames, uint64_t route, uint32_t rate,
                                           uint8_t null_backend, const float *initial, uint32_t initial_frames,
                                           cma_stream **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    uint32_t channels;
    cma_stream_output playback;
    if (null_backend > 1u || !cma_stream_unpack_route(route, &channels, &playback)) return MA_INVALID_ARGS;
    return cma_stream_begin(capacity_frames, channels, rate, null_backend, initial, initial_frames, playback, output);
}

CMA_EXPORT uint32_t cma_stream_queued(cma_stream *stream) {
    return stream ? ma_pcm_rb_available_read(&stream->ring) : 0;
}

CMA_EXPORT uint64_t cma_stream_underrun(const cma_stream *stream) {
    return stream ? atomic_load_explicit(&stream->underrun, memory_order_relaxed) : 0;
}

CMA_EXPORT void cma_stream_close(cma_stream *stream) {
    if (!stream) return;
    ma_device_uninit(&stream->device);
    ma_context_uninit(&stream->context);
    ma_pcm_rb_uninit(&stream->ring);
    free(stream);
}

typedef union {
    ma_lpf_node lpf;
    ma_hpf_node hpf;
    ma_bpf_node bpf;
    ma_notch_node notch;
    ma_peak_node peak;
    ma_loshelf_node low;
    ma_hishelf_node high;
    ma_delay_node delay;
    ma_splitter_node split;
    ma_biquad_node biquad;
} cma_native_effect;

// Track native allocations so a partially initialized upstream node cannot
// leak its DSP heap if a later allocation fails. The payload is max-aligned.
typedef union cma_effect_alloc cma_effect_alloc;
union cma_effect_alloc {
    max_align_t alignment;
    struct { cma_effect_alloc *next, *prev; } links;
};

struct cma_effect_chain {
    ma_node_graph graph;
    ma_audio_buffer_ref input;
    ma_data_source_node source;
    cma_native_effect nodes[CMA_FX_MAX];
    uint32_t kinds[CMA_FX_MAX], count, channels;
    int has_split;
    cma_effect_alloc *allocations;
    ma_allocation_callbacks alloc;
};

static void *cma_effect_malloc(size_t size, void *owner) {
    cma_effect_chain *chain = owner;
    if (size > SIZE_MAX - sizeof(cma_effect_alloc)) return NULL;
    cma_effect_alloc *allocation = malloc(sizeof(*allocation) + size);
    if (!allocation) return NULL;
    allocation->links.next = chain->allocations;
    allocation->links.prev = NULL;
    if (chain->allocations) chain->allocations->links.prev = allocation;
    chain->allocations = allocation;
    return allocation + 1;
}

static void cma_effect_free(void *ptr, void *owner) {
    if (!ptr) return;
    cma_effect_chain *chain = owner;
    cma_effect_alloc *allocation = (cma_effect_alloc *)ptr - 1;
    if (allocation->links.prev) allocation->links.prev->links.next = allocation->links.next;
    else chain->allocations = allocation->links.next;
    if (allocation->links.next) allocation->links.next->links.prev = allocation->links.prev;
    free(allocation);
}

static void cma_effect_free_chain(cma_effect_chain *chain) {
    while (chain->allocations) cma_effect_free(chain->allocations + 1, chain);
    free(chain);
}

static int cma_biquad_valid(const cma_biquad_spec *spec) {
    // Normalize pole coordinates by the permitted radius. For a real
    // monic quadratic z^2 + a1*z + a2, the Jury conditions on these
    // scaled coefficients keep both poles strictly inside that radius.
    const double radius = 0.999;
    const double a1 = spec->a1 / radius;
    const double a2 = spec->a2 / (radius * radius);
    return spec->b0 >= -8 && spec->b0 <= 8 && spec->b1 >= -8 && spec->b1 <= 8 &&
           spec->b2 >= -8 && spec->b2 <= 8 && a2 > -1 && a2 < 1 &&
           1 + a1 + a2 > 0 && 1 - a1 + a2 > 0;
}

static int cma_effect_valid(const cma_effect_spec *spec, uint32_t rate, uint32_t channels,
                            size_t *delay_samples) {
    if (spec->kind == CMA_FX_SPLIT) return 1;
    if (spec->kind == CMA_FX_DELAY) {
        if (spec->amount == 0 || spec->amount > rate * 2 || !(spec->gain >= 0 && spec->gain <= 0.99)) return 0;
        size_t samples = (size_t)spec->amount * channels;
        if (samples > CMA_LIMIT - *delay_samples) return 0;
        *delay_samples += samples;
        return 1;
    }
    if (!(spec->frequency >= 1 && spec->frequency < rate * 0.5)) return 0;
    switch (spec->kind) {
        case CMA_FX_LOW_PASS:
        case CMA_FX_HIGH_PASS:
            return spec->amount >= 1 && spec->amount <= 8;
        case CMA_FX_BAND_PASS:
            return spec->amount >= 2 && spec->amount <= 8 && spec->amount % 2 == 0;
        case CMA_FX_NOTCH:
            return spec->q >= 0.01 && spec->q <= 20;
        case CMA_FX_PEAK:
        case CMA_FX_LOW_SHELF:
        case CMA_FX_HIGH_SHELF:
            return spec->q >= 0.01 && spec->q <= 20 && spec->gain >= -24 && spec->gain <= 24;
        default: return 0;
    }
}

static ma_result cma_effect_init_node(cma_effect_chain *chain, uint32_t index,
                                     const cma_effect_spec *spec, const cma_biquad_spec *biquads,
                                     uint32_t rate) {
    const uint32_t channels = chain->channels;
    cma_native_effect *node = &chain->nodes[index];
#define CMA_FX_INIT(kind, member, type, ...) \
    case kind: { \
        const ma_##type##_node_config cfg = ma_##type##_node_config_init(channels, rate, __VA_ARGS__); \
        return ma_##type##_node_init(&chain->graph, &cfg, &chain->alloc, &node->member); \
    }
    switch (spec->kind) {
        CMA_FX_INIT(CMA_FX_LOW_PASS, lpf, lpf, spec->frequency, spec->amount)
        CMA_FX_INIT(CMA_FX_HIGH_PASS, hpf, hpf, spec->frequency, spec->amount)
        CMA_FX_INIT(CMA_FX_BAND_PASS, bpf, bpf, spec->frequency, spec->amount)
        CMA_FX_INIT(CMA_FX_NOTCH, notch, notch, spec->q, spec->frequency)
        CMA_FX_INIT(CMA_FX_PEAK, peak, peak, spec->gain, spec->q, spec->frequency)
        CMA_FX_INIT(CMA_FX_LOW_SHELF, low, loshelf, spec->gain, spec->q, spec->frequency)
        CMA_FX_INIT(CMA_FX_HIGH_SHELF, high, hishelf, spec->gain, spec->q, spec->frequency)
        CMA_FX_INIT(CMA_FX_DELAY, delay, delay, spec->amount, (float)spec->gain)
        case CMA_FX_BIQUAD: {
            const cma_biquad_spec bq = biquads[spec->amount];
            const ma_biquad_node_config cfg = ma_biquad_node_config_init(channels, bq.b0, bq.b1, bq.b2,
                                                                       1.0f, bq.a1, bq.a2);
            return ma_biquad_node_init(&chain->graph, &cfg, &chain->alloc, &node->biquad);
        }
        case CMA_FX_SPLIT: {
            const ma_splitter_node_config cfg = ma_splitter_node_config_init(channels);
            return ma_splitter_node_init(&chain->graph, &cfg, &chain->alloc, &node->split);
        }
        default: return MA_INVALID_ARGS;
    }
#undef CMA_FX_INIT
}

static void cma_effect_close_nodes(cma_effect_chain *chain) {
    while (chain->count != 0) {
        const uint32_t index = --chain->count;
        cma_native_effect *node = &chain->nodes[index];
        switch (chain->kinds[index]) {
            case CMA_FX_LOW_PASS: ma_lpf_node_uninit(&node->lpf, &chain->alloc); break;
            case CMA_FX_HIGH_PASS: ma_hpf_node_uninit(&node->hpf, &chain->alloc); break;
            case CMA_FX_BAND_PASS: ma_bpf_node_uninit(&node->bpf, &chain->alloc); break;
            case CMA_FX_NOTCH: ma_notch_node_uninit(&node->notch, &chain->alloc); break;
            case CMA_FX_PEAK: ma_peak_node_uninit(&node->peak, &chain->alloc); break;
            case CMA_FX_LOW_SHELF: ma_loshelf_node_uninit(&node->low, &chain->alloc); break;
            case CMA_FX_HIGH_SHELF: ma_hishelf_node_uninit(&node->high, &chain->alloc); break;
            case CMA_FX_DELAY: ma_delay_node_uninit(&node->delay, &chain->alloc); break;
            case CMA_FX_SPLIT: ma_splitter_node_uninit(&node->split, &chain->alloc); break;
            case CMA_FX_BIQUAD: ma_biquad_node_uninit(&node->biquad, &chain->alloc); break;
        }
    }
}

static int cma_effect_routes_valid(const cma_effect_spec *specs, uint32_t count,
                                  const cma_effect_route *routes, uint32_t route_count) {
    if (!routes || route_count == 0 || route_count > CMA_FX_MAX_ROUTES) return 0;
    uint8_t outputs[CMA_FX_MAX + 1] = {0};
    uint8_t has_input[CMA_FX_MAX + 2] = {0};
    for (uint32_t i = 0; i < route_count; ++i) {
        const cma_effect_route route = routes[i];
        if (route.source > count || route.destination > count + 1 || route.source >= route.destination ||
            !(route.gain >= 0.0f && route.gain <= 1.0f)) return 0;
        const uint32_t buses = route.source > 0 && specs[route.source - 1].kind == CMA_FX_SPLIT ? 2 : 1;
        if (route.bus >= buses) return 0;
        const uint8_t bit = (uint8_t)(1U << route.bus);
        if (outputs[route.source] & bit) return 0;
        outputs[route.source] |= bit;
        has_input[route.destination] = 1;
    }
    // With strictly forward edges, requiring a predecessor and a route for
    // every output proves that each node lies on an input-to-output path.
    if (outputs[0] != 1 || !has_input[count + 1]) return 0;
    for (uint32_t i = 0; i < count; ++i) {
        if (!has_input[i + 1] || outputs[i + 1] != (specs[i].kind == CMA_FX_SPLIT ? 3 : 1)) return 0;
    }
    return 1;
}

static int32_t cma_effect_graph_build(uint32_t rate, uint32_t channels, const cma_effect_spec *specs,
                                      uint32_t count, const cma_effect_route *routes, uint32_t route_count,
                                      const cma_biquad_spec *biquads, uint32_t biquad_count,
                                      cma_effect_chain **output) {
    if (!output) return MA_INVALID_ARGS;
    *output = NULL;
    if (!cma_format_ok(channels, rate) || count > CMA_FX_MAX || (count != 0 && !specs) ||
        biquad_count > count || (biquad_count != 0 && !biquads)) return MA_INVALID_ARGS;
    if (!cma_effect_routes_valid(specs, count, routes, route_count)) return MA_INVALID_ARGS;
    for (uint32_t i = 0; i < biquad_count; ++i) {
        if (!cma_biquad_valid(&biquads[i])) return MA_INVALID_ARGS;
    }
    size_t delay_samples = 0;
    for (uint32_t i = 0; i < count; ++i) {
        if (specs[i].kind == CMA_FX_BIQUAD) {
            if (specs[i].amount >= biquad_count) return MA_INVALID_ARGS;
        } else if (!cma_effect_valid(&specs[i], rate, channels, &delay_samples)) {
            return MA_INVALID_ARGS;
        }
    }

    cma_effect_chain *chain = calloc(1, sizeof(*chain));
    if (!chain) return MA_OUT_OF_MEMORY;
    chain->channels = channels;
    chain->alloc = (ma_allocation_callbacks){chain, cma_effect_malloc, NULL, cma_effect_free};
    const ma_node_graph_config graph_config = ma_node_graph_config_init(channels);
    ma_result result = ma_node_graph_init(&graph_config, &chain->alloc, &chain->graph);
    if (result != MA_SUCCESS) goto free_chain;
    result = ma_audio_buffer_ref_init(ma_format_f32, channels, NULL, 0, &chain->input);
    if (result != MA_SUCCESS) goto close_graph;
    const ma_data_source_node_config source_config = ma_data_source_node_config_init(&chain->input);
    result = ma_data_source_node_init(&chain->graph, &source_config, &chain->alloc, &chain->source);
    if (result != MA_SUCCESS) goto close_input;

    for (uint32_t i = 0; i < count; ++i) {
        result = cma_effect_init_node(chain, i, &specs[i], biquads, rate);
        if (result != MA_SUCCESS) goto close_nodes;
        chain->kinds[chain->count++] = specs[i].kind;
        if (specs[i].kind == CMA_FX_SPLIT) chain->has_split = 1;
    }
    for (uint32_t i = 0; i < route_count; ++i) {
        const cma_effect_route route = routes[i];
        ma_node *source = route.source == 0 ? (ma_node *)&chain->source : (ma_node *)&chain->nodes[route.source - 1];
        ma_node *dest = route.destination == count + 1 ? ma_node_graph_get_endpoint(&chain->graph)
                                                       : (ma_node *)&chain->nodes[route.destination - 1];
        result = ma_node_attach_output_bus(source, route.bus, dest, 0);
        if (result != MA_SUCCESS) goto close_nodes;
        if (route.gain != 1.0f) {
            result = ma_node_set_output_bus_volume(source, route.bus, route.gain);
            if (result != MA_SUCCESS) goto close_nodes;
        }
    }
    *output = chain;
    return MA_SUCCESS;

close_nodes:
    cma_effect_close_nodes(chain);
    ma_data_source_node_uninit(&chain->source, &chain->alloc);
close_input:
    ma_audio_buffer_ref_uninit(&chain->input);
close_graph:
    ma_node_graph_uninit(&chain->graph, &chain->alloc);
free_chain:
    cma_effect_free_chain(chain);
    return result;
}

CMA_EXPORT int32_t cma_effect_graph_open(uint32_t rate, uint32_t channels, const cma_effect_spec *specs,
                                         uint32_t count, const cma_effect_route *routes, uint32_t route_count,
                                         cma_effect_chain **output) {
    return cma_effect_graph_build(rate, channels, specs, count, routes, route_count, NULL, 0, output);
}

CMA_EXPORT int32_t cma_effect_graph_open_biquads(uint32_t rate, uint32_t channels,
                                                  const cma_effect_spec *specs, uint32_t count,
                                                  const cma_effect_route *routes, uint32_t route_count,
                                                  const cma_biquad_spec *biquads, uint32_t biquad_count,
                                                  cma_effect_chain **output) {
    return cma_effect_graph_build(rate, channels, specs, count, routes, route_count, biquads, biquad_count, output);
}

CMA_EXPORT int32_t cma_effect_open(uint32_t rate, uint32_t channels, const cma_effect_spec *specs,
                                   uint32_t count, cma_effect_chain **output) {
    if (count > CMA_FX_MAX) {
        if (output) *output = NULL;
        return MA_INVALID_ARGS;
    }
    cma_effect_route routes[CMA_FX_MAX + 1];
    for (uint32_t i = 0; i <= count; ++i) {
        routes[i] = (cma_effect_route){i, 0, i + 1, 1.0f};
    }
    return cma_effect_graph_open(rate, channels, specs, count, routes, count + 1, output);
}

CMA_EXPORT int32_t cma_effect_process(cma_effect_chain *chain, const float *input, float *output,
                                      uint64_t frames) {
    if (!chain || frames > CMA_LIMIT / chain->channels || (frames != 0 && (!input || !output))) {
        return MA_INVALID_ARGS;
    }
    if (frames == 0) return MA_SUCCESS;
    ma_result result = ma_audio_buffer_ref_set_data(&chain->input, input, frames);
    if (result != MA_SUCCESS) return result;
    for (ma_uint64 done = 0; done < frames;) {
        ma_uint64 count = frames - done;
        // A stock splitter caches one chunk for all of its output buses.
        // Pulling several chunks at once can consume one whole arm before
        // another; drain every arm before advancing the shared source.
        if (chain->has_split && count > MA_DEFAULT_NODE_CACHE_CAP_IN_FRAMES_PER_BUS) {
            count = MA_DEFAULT_NODE_CACHE_CAP_IN_FRAMES_PER_BUS;
        }
        ma_uint64 read = 0;
        result = ma_node_graph_read_pcm_frames(&chain->graph, output + done * chain->channels, count, &read);
        if (result == MA_SUCCESS && read != count) result = MA_IO_ERROR;
        if (result != MA_SUCCESS) break;
        done += count;
    }
    // The borrowed PCM must never remain reachable once the synchronous call returns.
    (void)ma_audio_buffer_ref_set_data(&chain->input, NULL, 0);
    return result;
}

CMA_EXPORT void cma_effect_close(cma_effect_chain *chain) {
    if (!chain) return;
    cma_effect_close_nodes(chain);
    ma_data_source_node_uninit(&chain->source, &chain->alloc);
    ma_audio_buffer_ref_uninit(&chain->input);
    ma_node_graph_uninit(&chain->graph, &chain->alloc);
    cma_effect_free_chain(chain);
}
