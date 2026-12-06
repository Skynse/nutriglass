#include "wifi.h"

#include <stdlib.h>
#include <string.h>

#include "esp_event.h"
#include "esp_log.h"
#include "esp_netif.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/event_groups.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "nvs.h"
#include "nvs_flash.h"

static const char *TAG = "ng_wifi";

#define NG_NVS_NAMESPACE "ng"
#define NG_NVS_KEY_SSID  "ssid"
#define NG_NVS_KEY_PASS  "pass"

#define NG_WIFI_GOT_IP_BIT BIT0

static esp_netif_t *s_netif;
static EventGroupHandle_t s_events;
static SemaphoreHandle_t s_lock;
static esp_timer_handle_t s_retry_timer;

static volatile ng_wifi_state_t s_state = NG_WIFI_IDLE;
static volatile bool s_got_ip;
static volatile bool s_scanning;
static volatile bool s_clearing;
static volatile int s_retry;
static bool s_has_creds;
static char s_ssid[33];

static bool nvs_open_ng(nvs_open_mode_t mode, nvs_handle_t *out)
{
    esp_err_t err = nvs_open(NG_NVS_NAMESPACE, mode, out);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "nvs_open(%s): %s", NG_NVS_NAMESPACE, esp_err_to_name(err));
        return false;
    }
    return true;
}

static bool load_credentials(char *ssid, size_t ssid_len, char *pass, size_t pass_len)
{
    nvs_handle_t h;
    bool found = false;
    ssid[0] = '\0';
    pass[0] = '\0';
    if (!nvs_open_ng(NVS_READONLY, &h)) {
        return false;
    }
    size_t len = ssid_len;
    if (nvs_get_str(h, NG_NVS_KEY_SSID, ssid, &len) == ESP_OK && ssid[0] != '\0') {
        len = pass_len;
        if (nvs_get_str(h, NG_NVS_KEY_PASS, pass, &len) != ESP_OK) {
            pass[0] = '\0';   // open network
        }
        found = true;
    }
    nvs_close(h);
    return found;
}

static esp_err_t save_credentials(const char *ssid, const char *pass)
{
    nvs_handle_t h;
    if (!nvs_open_ng(NVS_READWRITE, &h)) {
        return ESP_ERR_NVS_NOT_INITIALIZED;
    }
    esp_err_t err = nvs_set_str(h, NG_NVS_KEY_SSID, ssid);
    if (err == ESP_OK) {
        err = nvs_set_str(h, NG_NVS_KEY_PASS, pass);
    }
    if (err == ESP_OK) {
        err = nvs_commit(h);
    }
    nvs_close(h);
    return err;
}

static void set_state(ng_wifi_state_t state)
{
    s_state = state;
}

static void apply_sta_config(const char *ssid, const char *pass)
{
    wifi_config_t wc;
    memset(&wc, 0, sizeof(wc));
    strlcpy((char *)wc.sta.ssid, ssid, sizeof(wc.sta.ssid));
    strlcpy((char *)wc.sta.password, pass, sizeof(wc.sta.password));
    wc.sta.threshold.authmode = WIFI_AUTH_OPEN;   // allow open + WPA/WPA2/WPA3
    wc.sta.pmf_cfg.capable = true;
    wc.sta.pmf_cfg.required = false;
    esp_err_t err = esp_wifi_set_config(WIFI_IF_STA, &wc);
    memset(&wc, 0, sizeof(wc));   // do not leave the password on the stack
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_wifi_set_config: %s", esp_err_to_name(err));
    }
}

static void retry_timer_cb(void *arg)
{
    (void)arg;
    if (!s_has_creds || s_clearing) {
        return;
    }
    set_state(NG_WIFI_CONNECTING);
    esp_err_t err = esp_wifi_connect();
    if (err != ESP_OK && err != ESP_ERR_WIFI_CONN && err != ESP_ERR_WIFI_STATE) {
        ESP_LOGW(TAG, "reconnect: %s", esp_err_to_name(err));
    }
}

static void wifi_event_handler(void *arg, esp_event_base_t base, int32_t id, void *data)
{
    (void)arg;
    (void)data;

    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        s_got_ip = false;
        xEventGroupClearBits(s_events, NG_WIFI_GOT_IP_BIT);
        if (s_scanning || s_clearing) {
            // Scan-induced disconnect: ng_wifi_scan() reconnects afterwards.
            return;
        }
        if (!s_has_creds) {
            set_state(NG_WIFI_IDLE);
            return;
        }
        if (s_retry >= NG_WIFI_MAX_RETRIES) {
            set_state(NG_WIFI_FAILED);
            ESP_LOGW(TAG, "giving up after %d reconnect attempts", s_retry);
            return;
        }
        uint32_t backoff_ms = 1000u << s_retry;   // 1, 2, 4, 8, 16 s
        if (backoff_ms > 16000u) {
            backoff_ms = 16000u;
        }
        s_retry++;
        set_state(NG_WIFI_CONNECTING);
        if (s_retry_timer != NULL) {
            esp_timer_stop(s_retry_timer);
            esp_timer_start_once(s_retry_timer, (uint64_t)backoff_ms * 1000ull);
        }
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        s_got_ip = true;
        s_retry = 0;
        set_state(NG_WIFI_CONNECTED);
        if (s_retry_timer != NULL) {
            esp_timer_stop(s_retry_timer);   // cancel a pending reconnect
        }
        xEventGroupSetBits(s_events, NG_WIFI_GOT_IP_BIT);
        ip_event_got_ip_t *ev = (ip_event_got_ip_t *)data;
        char ip[16] = {0};
        esp_ip4addr_ntoa(&ev->ip_info.ip, ip, sizeof(ip));
        ESP_LOGI(TAG, "got ip %s", ip);
    }
}

esp_err_t ng_wifi_init(void)
{
    if (s_lock == NULL) {
        s_lock = xSemaphoreCreateMutex();
        if (s_lock == NULL) {
            return ESP_ERR_NO_MEM;
        }
    }
    if (s_events == NULL) {
        s_events = xEventGroupCreate();
        if (s_events == NULL) {
            return ESP_ERR_NO_MEM;
        }
    }

    esp_err_t err = esp_netif_init();
    if (err != ESP_OK && err != ESP_ERR_INVALID_STATE) {
        ESP_LOGE(TAG, "esp_netif_init: %s", esp_err_to_name(err));
        return err;
    }
    err = esp_event_loop_create_default();
    if (err != ESP_OK && err != ESP_ERR_INVALID_STATE) {
        ESP_LOGE(TAG, "esp_event_loop_create_default: %s", esp_err_to_name(err));
        return err;
    }
    s_netif = esp_netif_create_default_wifi_sta();
    if (s_netif == NULL) {
        return ESP_FAIL;
    }

    wifi_init_config_t init_cfg = WIFI_INIT_CONFIG_DEFAULT();
    err = esp_wifi_init(&init_cfg);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "esp_wifi_init: %s", esp_err_to_name(err));
        return err;
    }
    // Credentials live in our NVS keys only; never let the driver persist them.
    esp_wifi_set_storage(WIFI_STORAGE_RAM);

    esp_event_handler_register(WIFI_EVENT, ESP_EVENT_ANY_ID, &wifi_event_handler, NULL);
    esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, &wifi_event_handler, NULL);

    const esp_timer_create_args_t timer_args = {
        .callback = retry_timer_cb,
        .name = "wifi_retry",
    };
    err = esp_timer_create(&timer_args, &s_retry_timer);
    if (err != ESP_OK) {
        ESP_LOGW(TAG, "esp_timer_create: %s", esp_err_to_name(err));
        s_retry_timer = NULL;
    }

    err = esp_wifi_set_mode(WIFI_MODE_STA);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "esp_wifi_set_mode: %s", esp_err_to_name(err));
        return err;
    }
    err = esp_wifi_start();
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "esp_wifi_start: %s", esp_err_to_name(err));
        return err;
    }
    // Camera streaming cares about latency, not power saving.
    esp_wifi_set_ps(WIFI_PS_NONE);

    char ssid[33] = {0};
    char pass[65] = {0};
    if (load_credentials(ssid, sizeof(ssid), pass, sizeof(pass))) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        strlcpy(s_ssid, ssid, sizeof(s_ssid));
        s_has_creds = true;
        s_retry = 0;
        xSemaphoreGive(s_lock);
        apply_sta_config(ssid, pass);
        memset(pass, 0, sizeof(pass));
        set_state(NG_WIFI_CONNECTING);
        err = esp_wifi_connect();
        if (err != ESP_OK && err != ESP_ERR_WIFI_STATE) {
            ESP_LOGW(TAG, "boot connect: %s", esp_err_to_name(err));
        }
        ESP_LOGI(TAG, "connecting to stored credentials without reboot");
    } else {
        set_state(NG_WIFI_IDLE);
        ESP_LOGI(TAG, "no stored credentials (idle)");
    }
    return ESP_OK;
}

esp_err_t ng_wifi_set_credentials(const char *ssid, const char *pass)
{
    if (ssid == NULL || pass == NULL) {
        return ESP_ERR_INVALID_ARG;
    }
    const size_t ssid_len = strlen(ssid);
    const size_t pass_len = strlen(pass);
    if (ssid_len == 0 || ssid_len > 32) {
        return ESP_ERR_INVALID_ARG;
    }
    if (pass_len > 64 || (pass_len > 0 && pass_len < 8)) {
        return ESP_ERR_INVALID_ARG;
    }
    if (s_lock == NULL || s_events == NULL) {
        return ESP_ERR_INVALID_STATE;
    }

    esp_err_t err = save_credentials(ssid, pass);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "saving credentials: %s", esp_err_to_name(err));
        return err;
    }

    xSemaphoreTake(s_lock, portMAX_DELAY);
    strlcpy(s_ssid, ssid, sizeof(s_ssid));
    s_has_creds = true;
    s_retry = 0;
    s_clearing = false;
    xSemaphoreGive(s_lock);

    if (s_retry_timer != NULL) {
        esp_timer_stop(s_retry_timer);
    }
    xEventGroupClearBits(s_events, NG_WIFI_GOT_IP_BIT);
    set_state(NG_WIFI_CONNECTING);
    esp_wifi_disconnect();   // ignore ESP_ERR_WIFI_NOT_CONNECT
    vTaskDelay(pdMS_TO_TICKS(100));
    apply_sta_config(ssid, pass);
    err = esp_wifi_connect();
    if (err != ESP_OK && err != ESP_ERR_WIFI_STATE && err != ESP_ERR_WIFI_CONN) {
        ESP_LOGW(TAG, "esp_wifi_connect: %s", esp_err_to_name(err));
    }

    EventBits_t bits = xEventGroupWaitBits(s_events, NG_WIFI_GOT_IP_BIT, pdFALSE, pdTRUE,
                                           pdMS_TO_TICKS(NG_WIFI_CONNECT_TIMEOUT_MS));
    if (bits & NG_WIFI_GOT_IP_BIT) {
        ESP_LOGI(TAG, "connected to new credentials");
        return ESP_OK;
    }
    set_state(NG_WIFI_FAILED);
    ESP_LOGW(TAG, "connection timed out after %d ms", NG_WIFI_CONNECT_TIMEOUT_MS);
    return ESP_ERR_TIMEOUT;
}

esp_err_t ng_wifi_clear_credentials(void)
{
    nvs_handle_t h;
    if (!nvs_open_ng(NVS_READWRITE, &h)) {
        return ESP_ERR_NVS_NOT_INITIALIZED;
    }
    esp_err_t e1 = nvs_erase_key(h, NG_NVS_KEY_SSID);
    esp_err_t e2 = nvs_erase_key(h, NG_NVS_KEY_PASS);
    esp_err_t err = nvs_commit(h);
    nvs_close(h);
    if (e1 != ESP_OK && e1 != ESP_ERR_NVS_NOT_FOUND) {
        ESP_LOGW(TAG, "erase ssid: %s", esp_err_to_name(e1));
    }
    if (e2 != ESP_OK && e2 != ESP_ERR_NVS_NOT_FOUND) {
        ESP_LOGW(TAG, "erase pass: %s", esp_err_to_name(e2));
    }
    if (err != ESP_OK) {
        return err;
    }

    s_clearing = true;
    if (s_retry_timer != NULL) {
        esp_timer_stop(s_retry_timer);
    }
    if (s_lock != NULL) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        s_has_creds = false;
        s_ssid[0] = '\0';
        s_retry = 0;
        xSemaphoreGive(s_lock);
    }
    s_got_ip = false;
    set_state(NG_WIFI_IDLE);
    esp_wifi_disconnect();   // ignore ESP_ERR_WIFI_NOT_CONNECT
    s_clearing = false;
    return ESP_OK;
}

bool ng_wifi_has_credentials(void)
{
    bool has;
    if (s_lock == NULL) {
        return false;
    }
    xSemaphoreTake(s_lock, portMAX_DELAY);
    has = s_has_creds;
    xSemaphoreGive(s_lock);
    return has;
}

bool ng_wifi_get_ip(char *buf, size_t len)
{
    if (buf == NULL || len == 0 || s_netif == NULL) {
        return false;
    }
    buf[0] = '\0';
    if (!s_got_ip) {
        return false;
    }
    esp_netif_ip_info_t info;
    if (esp_netif_get_ip_info(s_netif, &info) != ESP_OK || info.ip.addr == 0) {
        return false;
    }
    return esp_ip4addr_ntoa(&info.ip, buf, len) != NULL;
}

int ng_wifi_get_rssi(void)
{
    if (!s_got_ip) {
        return 0;
    }
    wifi_ap_record_t ap;
    if (esp_wifi_sta_get_ap_info(&ap) != ESP_OK) {
        return 0;
    }
    return ap.rssi;
}

ng_wifi_state_t ng_wifi_state(void)
{
    return s_state;
}

const char *ng_wifi_state_name(ng_wifi_state_t state)
{
    switch (state) {
    case NG_WIFI_CONNECTED: return "connected";
    case NG_WIFI_CONNECTING: return "connecting";
    case NG_WIFI_FAILED: return "failed";
    case NG_WIFI_IDLE:
    default: return "idle";
    }
}

bool ng_wifi_get_ssid(char *buf, size_t len)
{
    if (buf == NULL || len == 0) {
        return false;
    }
    bool has = false;
    buf[0] = '\0';
    if (s_lock != NULL) {
        xSemaphoreTake(s_lock, portMAX_DELAY);
        if (s_has_creds) {
            strlcpy(buf, s_ssid, len);
            has = buf[0] != '\0';
        }
        xSemaphoreGive(s_lock);
    }
    return has;
}

static int ap_cmp_rssi(const void *a, const void *b)
{
    const ng_wifi_ap_t *ea = (const ng_wifi_ap_t *)a;
    const ng_wifi_ap_t *eb = (const ng_wifi_ap_t *)b;
    return (eb->rssi > ea->rssi) - (eb->rssi < ea->rssi);
}

int ng_wifi_scan(ng_wifi_ap_t *out, size_t max)
{
    if (out == NULL || max == 0) {
        return -1;
    }
    const bool was_connected = s_got_ip;
    s_scanning = true;

    wifi_scan_config_t scan = {
        .show_hidden = false,
        .scan_type = WIFI_SCAN_TYPE_ACTIVE,
    };
    esp_err_t err = esp_wifi_scan_start(&scan, true);
    if (err != ESP_OK) {
        s_scanning = false;
        if (was_connected && !s_got_ip) {
            esp_wifi_connect();
        }
        ESP_LOGW(TAG, "esp_wifi_scan_start: %s", esp_err_to_name(err));
        return -1;
    }

    wifi_ap_record_t *records = calloc(max, sizeof(wifi_ap_record_t));
    if (records == NULL) {
        s_scanning = false;
        esp_wifi_clear_ap_list();
        return -1;
    }
    uint16_t count = (uint16_t)max;
    err = esp_wifi_scan_get_ap_records(&count, records);
    if (err != ESP_OK) {
        free(records);
        s_scanning = false;
        esp_wifi_clear_ap_list();
        ESP_LOGW(TAG, "esp_wifi_scan_get_ap_records: %s", esp_err_to_name(err));
        return -1;
    }
    if (count > max) {
        count = (uint16_t)max;
    }
    int n = 0;
    for (uint16_t i = 0; i < count; i++) {
        strlcpy(out[n].ssid, (const char *)records[i].ssid, sizeof(out[n].ssid));
        out[n].rssi = records[i].rssi;
        out[n].secure = records[i].authmode != WIFI_AUTH_OPEN;
        n++;
    }
    free(records);
    s_scanning = false;
    if (was_connected && !s_got_ip) {
        esp_wifi_connect();   // scanning can briefly drop the STA link
    }
    qsort(out, (size_t)n, sizeof(out[0]), ap_cmp_rssi);
    return n;
}
