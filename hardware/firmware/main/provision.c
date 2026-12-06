// Serial provisioning protocol.
//
// Reads newline-terminated ASCII lines from USB Serial/JTAG and answers the
// commands in docs/contracts.md §2. Every response line is assembled in memory
// and written with one usb_serial_jtag_write_bytes() call under a mutex, so the
// host never observes interleaved partial lines. The WiFi password is never
// echoed, logged or printed.
#include "provision.h"

#include <inttypes.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include "driver/usb_serial_jtag.h"
#include "esp_log.h"
#include "esp_mac.h"
#include "esp_system.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"

#include "ng_state.h"
#include "ng_util.h"
#include "wifi.h"

static const char *TAG = "ng_prov";

#define NG_PROV_TASK_STACK   6144
#define NG_PROV_TASK_PRIO    4
#define NG_PROV_TASK_CORE    0
#define NG_PROV_LINE_MAX     512
#define NG_PROV_TX_TIMEOUT_MS 1000
#define NG_PROV_LOG_TIMEOUT_MS 20

static SemaphoreHandle_t s_tx_lock;
static bool s_driver_ok;

static void tx_raw(const char *data, size_t len, uint32_t timeout_ms)
{
    if (len == 0) {
        return;
    }
    if (s_driver_ok) {
        usb_serial_jtag_write_bytes(data, len, pdMS_TO_TICKS(timeout_ms));
    } else {
        fwrite(data, 1, len, stdout);
        fflush(stdout);
    }
}

// Console log sink: same mutex as protocol responses, so an ESP_LOG line can
// never land in the middle of a response line.
static int prov_log_vprintf(const char *fmt, va_list ap)
{
    char buf[256];
    va_list copy;
    va_copy(copy, ap);
    int n = vsnprintf(buf, sizeof(buf), fmt, copy);
    va_end(copy);
    if (n <= 0) {
        return n;
    }
    size_t len = (size_t)n < sizeof(buf) ? (size_t)n : sizeof(buf) - 1;
    if (s_tx_lock != NULL) {
        xSemaphoreTake(s_tx_lock, portMAX_DELAY);
        tx_raw(buf, len, NG_PROV_LOG_TIMEOUT_MS);
        xSemaphoreGive(s_tx_lock);
    }
    return n;
}

void ng_provision_emit(const char *line)
{
    if (line == NULL || s_tx_lock == NULL) {
        return;
    }
    char buf[NG_PROV_LINE_MAX];
    size_t len = strnlen(line, NG_PROV_LINE_MAX - 2);
    memcpy(buf, line, len);
    buf[len++] = '\n';

    xSemaphoreTake(s_tx_lock, portMAX_DELAY);
    tx_raw(buf, len, NG_PROV_TX_TIMEOUT_MS);
    xSemaphoreGive(s_tx_lock);
}

// ----------------------------------------------------------------- commands

static void cmd_hello(void)
{
    uint8_t mac[6] = {0};
    esp_read_mac(mac, ESP_MAC_WIFI_STA);
    char raw[32];
    snprintf(raw, sizeof(raw), "%02X:%02X:%02X:%02X:%02X:%02X", mac[0], mac[1], mac[2], mac[3],
             mac[4], mac[5]);
    char encoded[96];
    ng_pct_encode(raw, encoded, sizeof(encoded));
    char out[192];
    snprintf(out, sizeof(out), "NG HELLO fw=%s proto=%d mac=%s", NG_FW_VERSION, NG_PROTO_VERSION,
             encoded);
    ng_provision_emit(out);
}

static void cmd_status(void)
{
    ng_status_t st;
    ng_state_get_status(&st);
    char ip[16] = {0};
    if (!ng_wifi_get_ip(ip, sizeof(ip))) {
        ip[0] = '\0';
    }
    char out[256];
    snprintf(out, sizeof(out),
             "NG STATE chewing=%d chews=%" PRIu32
             " rate_cpm=%.1f envelope=%.1f noise=%.1f threshold=%.1f ip=%s",
             st.chewing ? 1 : 0, st.chews, st.rate_cpm, st.envelope, st.noise, st.threshold, ip);
    ng_provision_emit(out);
}

static void cmd_wifi_status(void)
{
    char ssid[33] = {0};
    char ssid_enc[128] = {0};
    if (ng_wifi_get_ssid(ssid, sizeof(ssid))) {
        ng_pct_encode(ssid, ssid_enc, sizeof(ssid_enc));
    }
    char ip[16] = {0};
    if (!ng_wifi_get_ip(ip, sizeof(ip))) {
        ip[0] = '\0';
    }
    const ng_wifi_state_t state = ng_wifi_state();
    char out[256];
    snprintf(out, sizeof(out), "NG WIFI STATUS ssid=%s ip=%s rssi=%d state=%s", ssid_enc, ip,
             ng_wifi_get_rssi(), ng_wifi_state_name(state));
    ng_provision_emit(out);
}

static void cmd_wifi_scan(void)
{
    ng_wifi_ap_t aps[24];
    const int n = ng_wifi_scan(aps, sizeof(aps) / sizeof(aps[0]));
    if (n < 0) {
        ng_provision_emit("NG WIFI ERR scan failed");
        return;
    }
    for (int i = 0; i < n; i++) {
        char ssid_enc[128];
        ng_pct_encode(aps[i].ssid, ssid_enc, sizeof(ssid_enc));
        char out[192];
        snprintf(out, sizeof(out), "NG NET ssid=%s rssi=%d secure=%d", ssid_enc, aps[i].rssi,
                 aps[i].secure ? 1 : 0);
        ng_provision_emit(out);
    }
    ng_provision_emit("NG SCAN END");
}

// `ssid=<pct> pass=<pct>` -> decoded values. Returns false on an unterminated
// escape (value longer than the destination buffer).
static bool parse_wifi_args(const char *args, char *ssid, size_t ssid_len, char *pass,
                            size_t pass_len, bool *has_ssid, bool *has_pass)
{
    char buf[512];
    strlcpy(buf, args, sizeof(buf));
    *has_ssid = false;
    *has_pass = false;
    char *save = NULL;
    for (char *tok = strtok_r(buf, " ", &save); tok != NULL; tok = strtok_r(NULL, " ", &save)) {
        char *eq = strchr(tok, '=');
        if (eq == NULL) {
            continue;
        }
        *eq = '\0';
        const char *key = tok;
        const char *val = eq + 1;
        if (strcmp(key, "ssid") == 0) {
            if (ng_pct_decode(val, ssid, ssid_len) != 0) {
                return false;
            }
            *has_ssid = true;
        } else if (strcmp(key, "pass") == 0) {
            if (ng_pct_decode(val, pass, pass_len) != 0) {
                return false;
            }
            *has_pass = true;
        }
    }
    return true;
}

static void cmd_wifi_set(const char *args)
{
    char ssid[33] = {0};
    char pass[65] = {0};
    bool has_ssid = false;
    bool has_pass = false;
    if (!parse_wifi_args(args, ssid, sizeof(ssid), pass, sizeof(pass), &has_ssid, &has_pass)) {
        memset(pass, 0, sizeof(pass));
        ng_provision_emit("NG WIFI ERR value too long");
        return;
    }
    if (!has_ssid || ssid[0] == '\0') {
        memset(pass, 0, sizeof(pass));
        ng_provision_emit("NG WIFI ERR missing ssid");
        return;
    }
    if (strlen(ssid) > 32) {
        memset(pass, 0, sizeof(pass));
        ng_provision_emit("NG WIFI ERR invalid ssid");
        return;
    }
    const size_t pass_len = has_pass ? strlen(pass) : 0;
    if (pass_len > 64 || (pass_len > 0 && pass_len < 8)) {
        memset(pass, 0, sizeof(pass));
        ng_provision_emit("NG WIFI ERR invalid pass");
        return;
    }

    ng_provision_emit("NG WIFI PROGRESS connecting");
    esp_err_t err = ng_wifi_set_credentials(ssid, pass);
    memset(pass, 0, sizeof(pass));
    if (err != ESP_OK) {
        char out[192];
        snprintf(out, sizeof(out), "NG WIFI ERR %s",
                 err == ESP_ERR_TIMEOUT ? "connect timeout" : esp_err_to_name(err));
        ng_provision_emit(out);
        return;
    }
    char ip[16] = {0};
    if (!ng_wifi_get_ip(ip, sizeof(ip))) {
        ip[0] = '\0';
    }
    char out[128];
    snprintf(out, sizeof(out), "NG WIFI OK ip=%s rssi=%d", ip, ng_wifi_get_rssi());
    ng_provision_emit(out);
}

static void cmd_wifi_clear(void)
{
    esp_err_t err = ng_wifi_clear_credentials();
    if (err == ESP_OK) {
        ng_provision_emit("NG WIFI CLEAR OK");
    } else {
        char out[192];
        snprintf(out, sizeof(out), "NG WIFI ERR %s", esp_err_to_name(err));
        ng_provision_emit(out);
    }
}

static void cmd_reboot(void)
{
    ng_provision_emit("NG OK rebooting");
    vTaskDelay(pdMS_TO_TICKS(250));
    esp_restart();
}

static void handle_line(char *line)
{
    size_t len = strlen(line);
    while (len > 0 && (line[len - 1] == '\r' || line[len - 1] == '\n')) {
        line[--len] = '\0';
    }
    if (len == 0) {
        return;
    }
    // Ignore anything that is not one of our commands (console noise, etc.).
    if (strcmp(line, "NG") == 0) {
        ng_provision_emit("NG ERROR unknown command");
        return;
    }
    if (strncmp(line, "NG ", 3) != 0) {
        return;
    }
    const char *cmd = line + 3;

    if (strcmp(cmd, "HELLO") == 0) {
        cmd_hello();
    } else if (strcmp(cmd, "WIFI SCAN") == 0) {
        cmd_wifi_scan();
    } else if (strcmp(cmd, "WIFI STATUS") == 0) {
        cmd_wifi_status();
    } else if (strcmp(cmd, "WIFI CLEAR") == 0) {
        cmd_wifi_clear();
    } else if (strcmp(cmd, "STATUS") == 0) {
        cmd_status();
    } else if (strcmp(cmd, "REBOOT") == 0) {
        cmd_reboot();
    } else if (strncmp(cmd, "WIFI SET ", 9) == 0) {
        cmd_wifi_set(cmd + 9);
    } else if (strcmp(cmd, "WIFI SET") == 0) {
        cmd_wifi_set("");
    } else {
        ng_provision_emit("NG ERROR unknown command");
    }
}

static void prov_task(void *arg)
{
    (void)arg;
    char chunk[128];
    char line[NG_PROV_LINE_MAX];
    size_t line_len = 0;
    bool overlong = false;

    while (true) {
        int n = 0;
        if (s_driver_ok) {
            n = usb_serial_jtag_read_bytes(chunk, sizeof(chunk), pdMS_TO_TICKS(50));
        } else {
            ssize_t r = read(STDIN_FILENO, chunk, sizeof(chunk));
            if (r > 0) {
                n = (int)r;
            } else {
                vTaskDelay(pdMS_TO_TICKS(20));
                continue;
            }
        }
        if (n <= 0) {
            continue;
        }

        for (int i = 0; i < n; i++) {
            const char c = chunk[i];
            if (c == '\n') {
                if (overlong) {
                    ng_provision_emit("NG ERROR line too long");
                    overlong = false;
                    line_len = 0;
                    continue;
                }
                line[line_len] = '\0';
                handle_line(line);
                line_len = 0;
            } else if (c != '\r') {
                if (line_len + 1 < sizeof(line)) {
                    line[line_len++] = c;
                } else {
                    overlong = true;
                }
            }
        }
    }
}

esp_err_t ng_provision_start(void)
{
    if (s_tx_lock == NULL) {
        s_tx_lock = xSemaphoreCreateMutex();
        if (s_tx_lock == NULL) {
            return ESP_ERR_NO_MEM;
        }
    }

    if (usb_serial_jtag_is_driver_installed()) {
        s_driver_ok = true;
    } else {
        usb_serial_jtag_driver_config_t cfg = {
            .tx_buffer_size = 1024,
            .rx_buffer_size = 1024,
        };
        esp_err_t err = usb_serial_jtag_driver_install(&cfg);
        if (err == ESP_OK || err == ESP_ERR_INVALID_STATE) {
            s_driver_ok = true;
        } else {
            ESP_LOGW(TAG, "usb_serial_jtag_driver_install: %s; falling back to VFS",
                     esp_err_to_name(err));
        }
    }

    if (s_driver_ok) {
        // Route ESP_LOG through the same mutex as protocol lines.
        esp_log_set_vprintf(prov_log_vprintf);
    }

    BaseType_t ok = xTaskCreatePinnedToCore(prov_task, "ng_prov", NG_PROV_TASK_STACK, NULL,
                                            NG_PROV_TASK_PRIO, NULL, NG_PROV_TASK_CORE);
    if (ok != pdPASS) {
        ESP_LOGE(TAG, "failed to create provisioning task");
        return ESP_ERR_NO_MEM;
    }
    ESP_LOGI(TAG, "provisioning on USB Serial/JTAG (driver=%s)", s_driver_ok ? "yes" : "no");
    return ESP_OK;
}
