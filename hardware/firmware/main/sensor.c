// Piezo jaw sensor: ADC1 channel 0 (GPIO1) -> 20 ms peak-to-peak windows ->
// chewing/rhythm detector.
//
// The detector is a line-for-line port of research/arduino/hardware.ino:
// envelope follower (attack 0.5 / release 0.15), adaptive noise floor
// (fall 0.05 / rise 0.0005, frozen while a pulse is high), hysteresis
// on/off thresholds, 250 ms refractory, 250..2000 ms rhythm gating,
// 2 pulses to start a bout, 3000 ms without a pulse to stop it.
//
// Sampling: ~80 points per 20 ms window, each point the mean of 8 ADC reads,
// the window value is max-min in millivolts. Points are paced 250 us apart for
// 19 ms; the remaining ~1 ms of each period is handed back to IDLE1 (and the
// task watchdog) via xTaskDelayUntil().

#include "sensor.h"

#include <inttypes.h>
#include <limits.h>
#include <math.h>
#include <string.h>

#include "esp_adc/adc_cali.h"
#include "esp_adc/adc_cali_scheme.h"
#include "esp_adc/adc_oneshot.h"
#include "esp_log.h"
#include "esp_rom_sys.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"

#include "ng_state.h"

static const char *TAG = "ng_sensor";

// ---------------------------------------------------------------- hardware
#define NG_PIEZO_ADC_UNIT      ADC_UNIT_1
#define NG_PIEZO_ADC_CHANNEL   ADC_CHANNEL_0      // GPIO1 = ADC1_CH0
#define NG_PIEZO_ATTEN         ADC_ATTEN_DB_12    // ~0..3.1 V (Arduino 11 dB)
#define NG_OVERSAMPLE          8

// ---------------------------------------------------------------- window
#define NG_WINDOW_MS           20
#define NG_POINTS_PER_WINDOW   76                 // ~80 points, 250 us apart
#define NG_POINT_INTERVAL_US   250
#define NG_SAMPLE_BUDGET_US    19000              // leave >=1 ms for IDLE1 per period
#define NG_SEED_WINDOWS        50                 // ~1 s noise floor seed
#define NG_BIAS_ALPHA          0.02f

// ---------------------------------------------------------------- detector
#define NG_MIN_PULSE_MV        6.0f
#define NG_PULSE_FACTOR        1.25f
#define NG_ATTACK              0.5f
#define NG_RELEASE             0.15f
#define NG_NOISE_FALL          0.05f
#define NG_NOISE_RISE          0.0005f
#define NG_MIN_CHEW_GAP_MS     250
#define NG_MAX_CHEW_GAP_MS     2000
#define NG_CHEWS_TO_START      2
#define NG_STOP_AFTER_MS       3000

#define NG_SENSOR_TASK_STACK   4096
#define NG_SENSOR_TASK_PRIO    6
#define NG_SENSOR_TASK_CORE    1

typedef struct {
    float noise_mv;
    float envelope_mv;
    bool pulse_high;
    bool chewing;
    uint64_t last_pulse_ms;
    uint32_t rhythm_count;
    uint32_t total_chews;
    uint64_t chew_start_ms;
    float rate_cpm;
} ng_detector_t;

static adc_oneshot_unit_handle_t s_adc;
static adc_cali_handle_t s_cali;
static ng_detector_t s_det;

static esp_err_t sensor_hw_init(void)
{
    adc_oneshot_unit_init_cfg_t unit_cfg = {
        .unit_id = NG_PIEZO_ADC_UNIT,
        .clk_src = ADC_RTC_CLK_SRC_DEFAULT,
        .ulp_mode = ADC_ULP_MODE_DISABLE,
    };
    esp_err_t err = adc_oneshot_new_unit(&unit_cfg, &s_adc);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "adc_oneshot_new_unit: %s", esp_err_to_name(err));
        return err;
    }
    adc_oneshot_chan_cfg_t chan_cfg = {
        .atten = NG_PIEZO_ATTEN,
        .bitwidth = ADC_BITWIDTH_DEFAULT,
    };
    err = adc_oneshot_config_channel(s_adc, NG_PIEZO_ADC_CHANNEL, &chan_cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "adc_oneshot_config_channel: %s", esp_err_to_name(err));
        return err;
    }

    adc_cali_curve_fitting_config_t cali_cfg = {
        .unit_id = NG_PIEZO_ADC_UNIT,
        .chan = NG_PIEZO_ADC_CHANNEL,
        .atten = NG_PIEZO_ATTEN,
        .bitwidth = ADC_BITWIDTH_DEFAULT,
    };
    err = adc_cali_create_scheme_curve_fitting(&cali_cfg, &s_cali);
    if (err != ESP_OK) {
        // Still usable, just less accurate: fall back to a linear raw->mV scale.
        ESP_LOGW(TAG, "ADC calibration unavailable (%s), using raw scaling", esp_err_to_name(err));
        s_cali = NULL;
    }
    return ESP_OK;
}

// Reads one window's peak-to-peak value in millivolts and reports the mean
// voltage (the mid-rail bias) through `mean_mv`.
static uint32_t sample_window(float *mean_mv)
{
    int lo = INT_MAX;
    int hi = INT_MIN;
    int64_t sum = 0;
    int n = 0;
    const int64_t start_us = esp_timer_get_time();

    for (int point = 0; point < NG_POINTS_PER_WINDOW; point++) {
        // Hard budget: even if ADC reads run slow, stop at 19 ms so the task
        // always yields the tail of the 20 ms period to IDLE1.
        if (point > 0 && esp_timer_get_time() - start_us >= NG_SAMPLE_BUDGET_US) {
            break;
        }
        const int64_t target_us = start_us + (int64_t)point * NG_POINT_INTERVAL_US;
        const int64_t now_us = esp_timer_get_time();
        if (target_us > now_us) {
            esp_rom_delay_us((uint32_t)(target_us - now_us));
        }

        int32_t acc = 0;
        int good = 0;
        for (int i = 0; i < NG_OVERSAMPLE; i++) {
            int raw = 0;
            if (adc_oneshot_read(s_adc, NG_PIEZO_ADC_CHANNEL, &raw) != ESP_OK) {
                continue;
            }
            int mv = raw;
            int calibrated = 0;
            if (s_cali != NULL && adc_cali_raw_to_voltage(s_cali, raw, &calibrated) == ESP_OK) {
                mv = calibrated;
            } else if (s_cali == NULL) {
                mv = raw * 3300 / 4095;
            }
            acc += mv;
            good++;
        }
        if (good == 0) {
            continue;
        }
        const int mv = acc / good;
        if (mv < lo) {
            lo = mv;
        }
        if (mv > hi) {
            hi = mv;
        }
        sum += mv;
        n++;
    }

    if (n == 0) {
        *mean_mv = 0.0f;
        return 0;
    }
    *mean_mv = (float)sum / (float)n;
    return (uint32_t)(hi - lo);
}

static void push_event(uint64_t now_ms, const char *name, float value)
{
    ng_event_t ev = {
        .device_ms = now_ms,
        .value = value,
    };
    strlcpy(ev.event, name, sizeof(ev.event));
    ng_state_push_event(&ev);
}

// One detector step; mirrors loop() in research/arduino/hardware.ino.
static void detector_step(uint32_t p2p_mv, uint64_t now_ms, float bias_mv)
{
    ng_detector_t *d = &s_det;

    // Envelope follower.
    d->envelope_mv += ((float)p2p_mv > d->envelope_mv ? NG_ATTACK : NG_RELEASE) *
                      ((float)p2p_mv - d->envelope_mv);

    // Adaptive noise floor: falls quickly, rises very slowly, frozen during a pulse.
    if (!d->pulse_high) {
        const float k = (d->envelope_mv < d->noise_mv) ? NG_NOISE_FALL : NG_NOISE_RISE;
        d->noise_mv += k * (d->envelope_mv - d->noise_mv);
    }

    const float on_thresh =
        d->noise_mv + fmaxf(NG_MIN_PULSE_MV, d->noise_mv * (NG_PULSE_FACTOR - 1.0f));
    const float off_thresh = d->noise_mv + 0.5f * (on_thresh - d->noise_mv);

    // Pulse detection with hysteresis + refractory period.
    if (!d->pulse_high && d->envelope_mv > on_thresh &&
        now_ms - d->last_pulse_ms >= NG_MIN_CHEW_GAP_MS) {
        d->pulse_high = true;
        const uint64_t gap = now_ms - d->last_pulse_ms;
        d->rhythm_count = (gap <= NG_MAX_CHEW_GAP_MS) ? d->rhythm_count + 1 : 1;
        d->last_pulse_ms = now_ms;

        if (!d->chewing && d->rhythm_count >= NG_CHEWS_TO_START) {
            d->chewing = true;
            d->chew_start_ms = now_ms;
            d->total_chews += d->rhythm_count;   // count the pulses that qualified it
            d->rate_cpm = (gap > 0) ? 60000.0f / (float)gap : 0.0f;
            push_event(now_ms, "chew.start", 0.0f);
        } else if (d->chewing) {
            d->total_chews++;
            d->rate_cpm = 60000.0f / (float)gap;
            push_event(now_ms, "chew", d->rate_cpm);
        }
    } else if (d->pulse_high && d->envelope_mv < off_thresh) {
        d->pulse_high = false;
    }

    // Stop condition.
    if (d->chewing && now_ms - d->last_pulse_ms > NG_STOP_AFTER_MS) {
        d->chewing = false;
        d->rhythm_count = 0;
        const float bout_ms = (float)(d->last_pulse_ms - d->chew_start_ms);
        d->rate_cpm = 0.0f;
        push_event(now_ms, "chew.stop", bout_ms);
    }

    ng_sample_t sample = {
        .device_ms = now_ms,
        .envelope = d->envelope_mv,
        .threshold = on_thresh,
        .noise = d->noise_mv,
        .chewing = d->chewing,
        .chews = d->total_chews,
        .rate_cpm = d->rate_cpm,
        .bias = bias_mv,
    };
    ng_state_push_sample(&sample);
}

static void sensor_task(void *arg)
{
    (void)arg;
    if (sensor_hw_init() != ESP_OK) {
        ESP_LOGE(TAG, "sensor disabled: ADC init failed");
        vTaskDelete(NULL);
        return;
    }

    TickType_t last_wake = xTaskGetTickCount();

    // Seed the noise estimate from relaxed-jaw windows, exactly like the sketch.
    float seed_sum = 0.0f;
    float bias = 0.0f;
    for (int i = 0; i < NG_SEED_WINDOWS; i++) {
        float mean_mv = 0.0f;
        seed_sum += (float)sample_window(&mean_mv);
        bias = (i == 0) ? mean_mv : bias + NG_BIAS_ALPHA * (mean_mv - bias);
        xTaskDelayUntil(&last_wake, pdMS_TO_TICKS(NG_WINDOW_MS));
    }
    memset(&s_det, 0, sizeof(s_det));
    s_det.noise_mv = seed_sum / (float)NG_SEED_WINDOWS;
    ESP_LOGI(TAG, "detector ready: noise=%.1f mV bias=%.1f mV", s_det.noise_mv, bias);

    while (true) {
        const uint64_t now_ms = ng_now_ms();
        float mean_mv = 0.0f;
        const uint32_t p2p_mv = sample_window(&mean_mv);
        bias += NG_BIAS_ALPHA * (mean_mv - bias);
        detector_step(p2p_mv, now_ms, bias);

        // Hand the rest of the 20 ms period back to IDLE1 / the task watchdog.
        xTaskDelayUntil(&last_wake, pdMS_TO_TICKS(NG_WINDOW_MS));
    }
}

esp_err_t ng_sensor_start(void)
{
    BaseType_t ok = xTaskCreatePinnedToCore(sensor_task, "ng_sensor", NG_SENSOR_TASK_STACK, NULL,
                                            NG_SENSOR_TASK_PRIO, NULL, NG_SENSOR_TASK_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create sensor task");
        return ESP_ERR_NO_MEM;
    }
    ESP_LOGI(TAG, "sensor task started on core %d @ %d Hz", NG_SENSOR_TASK_CORE, NG_SENSOR_HZ);
    return ESP_OK;
}
