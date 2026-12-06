#include "camera.h"

#include <stdio.h>
#include <string.h>

#include "esp_log.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

static const char *TAG = "ng_camera";

// Freenove FNK0085-style ESP32-S3-CAM pin map (OV3660, no PWDN/RESET lines).
#define NG_CAM_PIN_PWDN    -1
#define NG_CAM_PIN_RESET   -1
#define NG_CAM_PIN_XCLK    15
#define NG_CAM_PIN_SIOD    4
#define NG_CAM_PIN_SIOC    5
#define NG_CAM_PIN_D7      16
#define NG_CAM_PIN_D6      17
#define NG_CAM_PIN_D5      18
#define NG_CAM_PIN_D4      12
#define NG_CAM_PIN_D3      10
#define NG_CAM_PIN_D2      8
#define NG_CAM_PIN_D1      9
#define NG_CAM_PIN_D0      11
#define NG_CAM_PIN_VSYNC   6
#define NG_CAM_PIN_HREF    7
#define NG_CAM_PIN_PCLK    13

#define NG_CAM_XCLK_HZ     20000000   // 20 MHz keeps heat/power down at VGA
#define NG_CAM_FALLBACK_XCLK_HZ 24000000
#define NG_CAM_JPEG_QUALITY 12
#define NG_CAM_FB_COUNT    2          // double buffer for ~5 fps JPEG capture
#define NG_CAM_MAX_ATTEMPTS 5
#define NG_CAM_RETRY_BACKOFF_US (10 * 1000 * 1000)

static SemaphoreHandle_t s_lock;
static bool s_initialized;
static int s_attempts;
static int64_t s_last_attempt_us;
static const char *s_name = "none";

static const char *sensor_name_from_id(const sensor_id_t *id)
{
    camera_sensor_info_t *info = esp_camera_sensor_get_info((sensor_id_t *)id);
    if (info != NULL && info->name != NULL) {
        return info->name;
    }
    return "camera";
}

static esp_err_t camera_init_once(int xclk_hz)
{
    camera_config_t cfg = {
        .pin_pwdn = NG_CAM_PIN_PWDN,
        .pin_reset = NG_CAM_PIN_RESET,
        .pin_xclk = NG_CAM_PIN_XCLK,
        .pin_sccb_sda = NG_CAM_PIN_SIOD,
        .pin_sccb_scl = NG_CAM_PIN_SIOC,
        .pin_d7 = NG_CAM_PIN_D7,
        .pin_d6 = NG_CAM_PIN_D6,
        .pin_d5 = NG_CAM_PIN_D5,
        .pin_d4 = NG_CAM_PIN_D4,
        .pin_d3 = NG_CAM_PIN_D3,
        .pin_d2 = NG_CAM_PIN_D2,
        .pin_d1 = NG_CAM_PIN_D1,
        .pin_d0 = NG_CAM_PIN_D0,
        .pin_vsync = NG_CAM_PIN_VSYNC,
        .pin_href = NG_CAM_PIN_HREF,
        .pin_pclk = NG_CAM_PIN_PCLK,
        .xclk_freq_hz = xclk_hz,
        .ledc_timer = LEDC_TIMER_0,
        .ledc_channel = LEDC_CHANNEL_0,
        .pixel_format = PIXFORMAT_JPEG,
        .frame_size = FRAMESIZE_VGA,
        .jpeg_quality = NG_CAM_JPEG_QUALITY,
        .fb_count = NG_CAM_FB_COUNT,
        .fb_location = CAMERA_FB_IN_PSRAM,
        .grab_mode = CAMERA_GRAB_LATEST,
        .sccb_i2c_port = -1,
    };

    esp_err_t err = esp_camera_init(&cfg);
    if (err != ESP_OK) {
        return err;
    }

    sensor_t *sensor = esp_camera_sensor_get();
    if (sensor != NULL) {
        sensor->set_framesize(sensor, FRAMESIZE_VGA);
        sensor->set_quality(sensor, NG_CAM_JPEG_QUALITY);
        s_name = sensor_name_from_id(&sensor->id);
    }
    return ESP_OK;
}

// Caller must hold s_lock.
static esp_err_t camera_init_locked(void)
{
    if (s_initialized) {
        return ESP_OK;
    }
    const int64_t now = esp_timer_get_time();
    if (s_attempts >= NG_CAM_MAX_ATTEMPTS) {
        return ESP_ERR_NOT_FOUND;
    }
    if (s_attempts > 0 && now - s_last_attempt_us < NG_CAM_RETRY_BACKOFF_US) {
        return ESP_ERR_NOT_FOUND;
    }
    s_attempts++;
    s_last_attempt_us = now;

    esp_err_t err = camera_init_once(NG_CAM_XCLK_HZ);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_camera_init(@%d Hz): %s (attempt %d/%d)", NG_CAM_XCLK_HZ,
                 esp_err_to_name(err), s_attempts, NG_CAM_MAX_ATTEMPTS);
        err = camera_init_once(NG_CAM_FALLBACK_XCLK_HZ);
        if (err != ESP_OK) {
            ESP_LOGW(TAG, "esp_camera_init(@%d Hz): %s", NG_CAM_FALLBACK_XCLK_HZ,
                     esp_err_to_name(err));
            return err;
        }
    }
    s_initialized = true;
    ESP_LOGI(TAG, "camera ready: %s, VGA JPEG q%d, fb_count=%d", s_name, NG_CAM_JPEG_QUALITY,
             NG_CAM_FB_COUNT);
    return ESP_OK;
}

void ng_camera_init(void)
{
    if (s_lock == NULL) {
        s_lock = xSemaphoreCreateMutex();
    }
}

esp_err_t ng_camera_ensure(void)
{
    if (s_lock == NULL) {
        return ESP_ERR_INVALID_STATE;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    esp_err_t err = camera_init_locked();
    xSemaphoreGive(s_lock);
    return err;
}

camera_fb_t *ng_camera_acquire(void)
{
    if (s_lock == NULL) {
        return NULL;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    if (camera_init_locked() != ESP_OK) {
        xSemaphoreGive(s_lock);
        return NULL;
    }
    camera_fb_t *fb = esp_camera_fb_get();
    if (fb == NULL) {
        ESP_LOGW(TAG, "esp_camera_fb_get returned NULL");
        xSemaphoreGive(s_lock);
        return NULL;
    }
    return fb;   // lock intentionally held until ng_camera_release()
}

void ng_camera_release(camera_fb_t *fb)
{
    if (fb != NULL) {
        esp_camera_fb_return(fb);
    }
    if (s_lock != NULL) {
        xSemaphoreGive(s_lock);
    }
}

void ng_camera_name(char *buf, size_t len)
{
    if (buf == NULL || len == 0) {
        return;
    }
    const char *name = s_name;
    if (name == NULL) {
        name = "none";
    }
    snprintf(buf, len, "%s", name);
}

static void camera_probe_task(void *arg)
{
    (void)arg;
    // Let WiFi/HTTP start first; a broken camera must not delay boot.
    vTaskDelay(pdMS_TO_TICKS(1500));
    esp_err_t err = ng_camera_ensure();
    if (err == ESP_OK) {
        char name[16];
        ng_camera_name(name, sizeof(name));
        ESP_LOGI(TAG, "background probe: %s detected", name);
    } else {
        ESP_LOGW(TAG, "background probe: camera unavailable (%s); /capture will return 503",
                 esp_err_to_name(err));
    }
    vTaskDelete(NULL);
}

void ng_camera_start_probe(void)
{
    if (s_lock == NULL) {
        ng_camera_init();
    }
    BaseType_t ok = xTaskCreatePinnedToCore(camera_probe_task, "ng_cam_probe", 6144, NULL, 3, NULL, 0);
    if (ok != pdPASS) {
        ESP_LOGW(TAG, "failed to start camera probe task; /capture will initialise lazily");
    }
}
