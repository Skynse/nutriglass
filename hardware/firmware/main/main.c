// NutriGlass — ESP32-S3-CAM firmware entry point.
//
// Core 0: WiFi, HTTP server, serial provisioning, camera probe.
// Core 1: 50 Hz piezo sensor + chewing detector.
#include "esp_err.h"
#include "esp_log.h"
#include "nvs_flash.h"

#include "camera.h"
#include "http.h"
#include "ng_state.h"
#include "provision.h"
#include "sensor.h"
#include "wifi.h"

static const char *TAG = "ng_main";

void app_main(void)
{
    esp_err_t err = nvs_flash_init();
    if (err == ESP_ERR_NVS_NO_FREE_PAGES || err == ESP_ERR_NVS_NEW_VERSION_FOUND) {
        ESP_LOGW(TAG, "erasing NVS partition (%s)", esp_err_to_name(err));
        ESP_ERROR_CHECK(nvs_flash_erase());
        err = nvs_flash_init();
    }
    if (err != ESP_OK) {
        // Without NVS we cannot persist credentials, but the device can still run.
        ESP_LOGE(TAG, "nvs_flash_init: %s", esp_err_to_name(err));
    }

    ESP_ERROR_CHECK(ng_state_init());
    ng_camera_init();

    // A missing camera or a WiFi failure must never stop the sensor/HTTP stack.
    if (ng_wifi_init() != ESP_OK) {
        ESP_LOGE(TAG, "WiFi init failed; continuing without WiFi");
    }
    if (ng_http_start() != ESP_OK) {
        ESP_LOGE(TAG, "HTTP server failed to start");
    }
    ESP_ERROR_CHECK(ng_sensor_start());

    // Install the USB Serial/JTAG driver last: it redirects ESP_LOG through the
    // provisioning mutex so protocol lines stay atomic.
    ESP_ERROR_CHECK(ng_provision_start());

    // Lazy camera: probe in the background, never block boot.
    ng_camera_start_probe();

    ESP_LOGI(TAG, "boot complete: fw=%s proto=%d", NG_FW_VERSION, NG_PROTO_VERSION);
}
