/* A deterministic audio device. All non-audio symbols come from raylib 5.5. */
#include <assert.h>
#include <stdint.h>
#include <stdlib.h>
#include <raylib.h>

struct rAudioBuffer {
    bool playing;
    bool paused;
    int16_t first;
    int16_t second;
    float volume;
    float pitch;
    float pan;
};

static bool ready;
static unsigned opened, closed, loaded, unloaded, live;

void InitAudioDevice(void) {
    assert(!ready && live == 0);
    ready = true;
    opened++;
}

bool IsAudioDeviceReady(void) { return ready; }

void CloseAudioDevice(void) {
    assert(ready && live == 0);
    ready = false;
    closed++;
}

Sound LoadSoundFromWave(Wave wave) {
    assert(ready && wave.data != NULL && wave.sampleSize == 16);
    rAudioBuffer *buffer = calloc(1, sizeof(*buffer));
    assert(buffer != NULL);
    loaded++;
    live++;
    if (wave.frameCount == 1) {
        /* Native conversion can fail after allocating its output buffer. */
        assert(wave.channels == 1 && wave.sampleRate == 8000);
        return (Sound){ .stream = { .buffer = buffer } };
    }
    assert(wave.frameCount == 48000 && wave.channels == 2 && wave.sampleRate == 48000);
    const int16_t *samples = wave.data;
    buffer->first = samples[0];
    buffer->second = samples[1];
    buffer->volume = 1.0f;
    buffer->pitch = 1.0f;
    buffer->pan = 0.5f;
    return (Sound){
        .stream = { .buffer = buffer, .sampleRate = 48000, .sampleSize = 32, .channels = 2 },
        .frameCount = wave.frameCount,
    };
}

bool IsSoundValid(Sound sound) {
    assert(ready);
    return sound.stream.buffer != NULL && sound.frameCount > 0;
}

void UnloadSound(Sound sound) {
    assert(ready && live > 0 && sound.stream.buffer != NULL);
    free(sound.stream.buffer);
    live--;
    unloaded++;
}

static rAudioBuffer *sample(Sound sound) {
    rAudioBuffer *buffer = sound.stream.buffer;
    assert(ready && buffer != NULL && sound.frameCount == 48000);
    assert(buffer->first == 1234 && buffer->second == -5678);
    return buffer;
}

void PlaySound(Sound sound) {
    rAudioBuffer *buffer = sample(sound);
    assert(buffer->volume == 0.25f && buffer->pitch == 1.5f && buffer->pan == 0.75f);
    buffer->playing = true;
    buffer->paused = false;
}

void PauseSound(Sound sound) {
    rAudioBuffer *buffer = sample(sound);
    assert(buffer->playing);
    buffer->paused = true;
}

void ResumeSound(Sound sound) {
    rAudioBuffer *buffer = sample(sound);
    assert(buffer->playing && buffer->paused);
    buffer->paused = false;
}

void StopSound(Sound sound) {
    rAudioBuffer *buffer = sample(sound);
    buffer->playing = false;
    buffer->paused = false;
}

bool IsSoundPlaying(Sound sound) {
    const rAudioBuffer *buffer = sample(sound);
    return buffer->playing && !buffer->paused;
}

void SetSoundVolume(Sound sound, float volume) { sample(sound)->volume = volume; }
void SetSoundPitch(Sound sound, float pitch) { sample(sound)->pitch = pitch; }
void SetSoundPan(Sound sound, float pan) { sample(sound)->pan = pan; }

bool carrot_audio_fixture_clean(void) {
    return opened == 2 && closed == 2 && loaded == 4 && unloaded == 4 && live == 0 && !ready;
}
