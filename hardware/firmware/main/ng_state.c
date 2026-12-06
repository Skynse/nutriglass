#include "ng_state.h"

#include <string.h>

#include "esp_heap_caps.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"

#include "ng_util.h"

static const char *TAG = "ng_state";

static SemaphoreHandle_t s_lock;
static ng_sample_t *s_samples;
static ng_event_t *s_events;

static uint64_t s_sample_seq;      // seq of the newest sample (0 = none yet)
static size_t s_sample_count;      // valid entries, <= NG_RING_SAMPLES
static size_t s_event_head;        // next write index
static size_t s_event_count;       // valid entries, <= NG_RING_EVENTS
static uint64_t s_event_seq;       // seq of the newest event
static uint64_t s_frames;

uint64_t ng_now_ms(void)
{
    return (uint64_t)(esp_timer_get_time() / 1000);
}

static void state_lock(void)
{
    if (s_lock != NULL) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
    }
}

static void state_unlock(void)
{
    if (s_lock != NULL) {
        xSemaphoreGive(s_lock);
    }
}

esp_err_t ng_state_init(void)
{
    if (s_lock != NULL) {
        return ESP_OK;
    }
    s_lock = xSemaphoreCreateMutex();
    if (s_lock == NULL) {
        return ESP_ERR_NO_MEM;
    }
    s_samples = ng_malloc_prefer_psram(NG_RING_SAMPLES * sizeof(ng_sample_t));
    s_events = ng_malloc_prefer_psram(NG_RING_EVENTS * sizeof(ng_event_t));
    if (s_samples == NULL || s_events == NULL) {
        ESP_LOGE(TAG, "ring allocation failed (samples=%p events=%p)", (void *)s_samples, (void *)s_events);
        return ESP_ERR_NO_MEM;
    }
    memset(s_samples, 0, NG_RING_SAMPLES * sizeof(ng_sample_t));
    memset(s_events, 0, NG_RING_EVENTS * sizeof(ng_event_t));
    ESP_LOGI(TAG, "rings: %u samples (%u B), %u events (%u B)",
             (unsigned)NG_RING_SAMPLES, (unsigned)(NG_RING_SAMPLES * sizeof(ng_sample_t)),
             (unsigned)NG_RING_EVENTS, (unsigned)(NG_RING_EVENTS * sizeof(ng_event_t)));
    return ESP_OK;
}

void ng_state_push_sample(const ng_sample_t *sample)
{
    if (sample == NULL) {
        return;
    }
    state_lock();
    s_sample_seq++;
    ng_sample_t copy = *sample;
    copy.seq = s_sample_seq;   // ring sequence owns seq numbers
    s_samples[s_sample_seq % NG_RING_SAMPLES] = copy;
    if (s_sample_count < NG_RING_SAMPLES) {
        s_sample_count++;
    }
    state_unlock();
}

void ng_state_push_event(const ng_event_t *event)
{
    if (event == NULL) {
        return;
    }
    state_lock();
    s_event_seq++;
    ng_event_t copy = *event;
    copy.seq = s_event_seq;
    s_events[s_event_head] = copy;
    s_event_head = (s_event_head + 1) % NG_RING_EVENTS;
    if (s_event_count < NG_RING_EVENTS) {
        s_event_count++;
    }
    state_unlock();
}

size_t ng_state_read_samples(uint64_t since, ng_sample_t *out, size_t max)
{
    size_t n = 0;
    if (out == NULL || max == 0) {
        return 0;
    }
    state_lock();
    if (s_sample_count > 0 && since < s_sample_seq) {
        uint64_t oldest = s_sample_seq - (s_sample_count - 1);
        uint64_t first = (since + 1 > oldest) ? since + 1 : oldest;
        for (uint64_t seq = first; seq <= s_sample_seq && n < max; seq++) {
            out[n++] = s_samples[seq % NG_RING_SAMPLES];
        }
    }
    state_unlock();
    return n;
}

size_t ng_state_read_events(uint64_t since, ng_event_t *out, size_t max)
{
    size_t n = 0;
    if (out == NULL || max == 0) {
        return 0;
    }
    state_lock();
    size_t oldest = (s_event_head + NG_RING_EVENTS - s_event_count) % NG_RING_EVENTS;
    for (size_t i = 0; i < s_event_count && n < max; i++) {
        const ng_event_t *e = &s_events[(oldest + i) % NG_RING_EVENTS];
        if (e->seq > since) {
            out[n++] = *e;
        }
    }
    state_unlock();
    return n;
}

bool ng_state_latest_sample(ng_sample_t *out)
{
    bool ok = false;
    if (out == NULL) {
        return false;
    }
    state_lock();
    if (s_sample_count > 0) {
        *out = s_samples[s_sample_seq % NG_RING_SAMPLES];
        ok = true;
    }
    state_unlock();
    return ok;
}

void ng_state_inc_frames(uint64_t *seq_out)
{
    state_lock();
    s_frames++;
    if (seq_out != NULL) {
        *seq_out = s_frames;
    }
    state_unlock();
}

void ng_state_get_status(ng_status_t *out)
{
    if (out == NULL) {
        return;
    }
    memset(out, 0, sizeof(*out));
    state_lock();
    out->frames = s_frames;
    if (s_sample_count > 0) {
        const ng_sample_t *s = &s_samples[s_sample_seq % NG_RING_SAMPLES];
        out->chewing = s->chewing;
        out->chews = s->chews;
        out->rate_cpm = s->rate_cpm;
        out->envelope = s->envelope;
        out->threshold = s->threshold;
        out->noise = s->noise;
    }
    state_unlock();
}
