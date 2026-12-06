// Shared firmware state: the 50 Hz sample ring, the chewing-event ring and the
// small status counters read by HTTP + the serial provisioning commands.
//
// A single FreeRTOS mutex protects both rings and the frame counter. The lock is
// only ever held for memcpy-sized work, so HTTP readers copy quickly and format
// their CSV outside the lock.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

#define NG_FW_VERSION     "0.1.0"
#define NG_PROTO_VERSION  1
#define NG_SENSOR_HZ      50

#define NG_RING_SAMPLES   2048
#define NG_RING_EVENTS    256

// One 20 ms jaw-sensor window, matching the `S,...` CSV contract.
typedef struct {
    uint64_t seq;
    uint64_t device_ms;
    float envelope;   // mV
    float threshold;  // on-threshold, mV
    float noise;      // adaptive noise floor, mV
    bool chewing;
    uint32_t chews;
    float rate_cpm;
    float bias;       // mid-rail bias of the piezo input, mV
} ng_sample_t;

// One `E,...` event. `event` is "chew.start", "chew" or "chew.stop".
typedef struct {
    uint64_t seq;
    uint64_t device_ms;
    char event[16];
    float value;
} ng_event_t;

// Snapshot of the latest detector state plus camera counters.
typedef struct {
    bool chewing;
    uint32_t chews;
    float rate_cpm;
    float envelope;
    float threshold;
    float noise;
    uint64_t frames;
} ng_status_t;

// Milliseconds since boot (esp_timer based, monotonic).
uint64_t ng_now_ms(void);

// Allocates the rings (preferring PSRAM). Call once, before any producer starts.
esp_err_t ng_state_init(void);

// Producers. Never drops data: blocks briefly for the ring mutex.
void ng_state_push_sample(const ng_sample_t *sample);
void ng_state_push_event(const ng_event_t *event);

// Readers. Copies every entry with `seq > since`, oldest first, up to `max`.
// Returns the number of entries written to `out`.
size_t ng_state_read_samples(uint64_t since, ng_sample_t *out, size_t max);
size_t ng_state_read_events(uint64_t since, ng_event_t *out, size_t max);

// Latest sample, for `NG STATUS`. Returns false before the first window.
bool ng_state_latest_sample(ng_sample_t *out);

// Bumps and returns the served-frame counter (X-Seq).
void ng_state_inc_frames(uint64_t *seq_out);

// Copies the latest detector state + frame counter for /status.
void ng_state_get_status(ng_status_t *out);
