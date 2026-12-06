// WiFi station management: NVS-backed credentials (namespace "ng", keys
// "ssid"/"pass"), boot-time connect without reboot, bounded reconnect and
// blocking scans for the serial provisioning protocol.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "esp_err.h"

typedef enum {
    NG_WIFI_IDLE = 0,   // no stored credentials / user cleared them
    NG_WIFI_CONNECTING,
    NG_WIFI_CONNECTED,
    NG_WIFI_FAILED,     // bounded reconnect attempts exhausted
} ng_wifi_state_t;

#define NG_WIFI_MAX_RETRIES 5
#define NG_WIFI_CONNECT_TIMEOUT_MS 20000

typedef struct {
    char ssid[33];
    int rssi;
    bool secure;
} ng_wifi_ap_t;

// Initialises netif/WiFi and connects without rebooting if credentials exist.
esp_err_t ng_wifi_init(void);

// Validates + stores credentials in NVS, (re)connects and waits up to
// NG_WIFI_CONNECT_TIMEOUT_MS for an IP. Returns ESP_OK on success.
esp_err_t ng_wifi_set_credentials(const char *ssid, const char *pass);

// Erases stored credentials and disconnects.
esp_err_t ng_wifi_clear_credentials(void);

// True when the `ng` namespace contains an SSID.
bool ng_wifi_has_credentials(void);

// Copies the current IPv4 address; returns false when not connected.
bool ng_wifi_get_ip(char *buf, size_t len);

// Current AP RSSI in dBm; 0 when not connected.
int ng_wifi_get_rssi(void);

ng_wifi_state_t ng_wifi_state(void);
const char *ng_wifi_state_name(ng_wifi_state_t state);

// Copies the stored SSID (may be empty); returns false if none.
bool ng_wifi_get_ssid(char *buf, size_t len);

// Blocking scan. Returns the number of APs written to `out`, or -1 on error.
int ng_wifi_scan(ng_wifi_ap_t *out, size_t max);
