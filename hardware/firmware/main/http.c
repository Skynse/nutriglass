// HTTP handlers: /status, /capture, /sensor?since=N, /events?since=N and a tiny
// index page. CSV bodies are built in PSRAM and sent with an explicit
// Content-Length; the sample/event ring is only locked while copying.
#include "http.h"

#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "esp_heap_caps.h"
#include "esp_http_server.h"
#include "esp_log.h"
#include "esp_timer.h"

#include "camera.h"
#include "ng_state.h"
#include "ng_util.h"
#include "wifi.h"

static const char *TAG = "ng_http";

#define NG_HTTP_STACK_SIZE 8192
#define NG_HTTP_MAX_SOCKETS 4
#define NG_SENSOR_LINE_MAX 144
#define NG_EVENT_LINE_MAX 96

static uint64_t parse_since(httpd_req_t *req)
{
    char query[96];
    char value[32];
    if (httpd_req_get_url_query_str(req, query, sizeof(query)) != ESP_OK) {
        return 0;
    }
    if (httpd_query_key_value(query, "since", value, sizeof(value)) != ESP_OK) {
        return 0;
    }
    return strtoull(value, NULL, 10);
}

static esp_err_t send_error(httpd_req_t *req, const char *status, const char *json_body)
{
    httpd_resp_set_status(req, status);
    httpd_resp_set_type(req, "application/json");
    httpd_resp_set_hdr(req, "Connection", "close");
    return httpd_resp_send(req, json_body, (ssize_t)strlen(json_body));
}

// ------------------------------------------------------------------- index

static esp_err_t h_index(httpd_req_t *req)
{
    static const char page[] =
        "NutriGlass firmware " NG_FW_VERSION "\n"
        "\n"
        "GET /status\n"
        "GET /capture\n"
        "GET /sensor?since=N\n"
        "GET /events?since=N\n";
    httpd_resp_set_type(req, "text/plain");
    httpd_resp_set_hdr(req, "Connection", "close");
    return httpd_resp_send(req, page, (ssize_t)(sizeof(page) - 1));
}

// ------------------------------------------------------------------ /status

static esp_err_t h_status(httpd_req_t *req)
{
    ng_status_t st;
    ng_state_get_status(&st);

    char ip[16] = {0};
    if (!ng_wifi_get_ip(ip, sizeof(ip))) {
        ip[0] = '\0';
    }
    char camera[32];
    ng_camera_name(camera, sizeof(camera));
    char camera_json[64];
    ng_json_escape(camera, camera_json, sizeof(camera_json));

    const unsigned heap_free =
        (unsigned)heap_caps_get_free_size(MALLOC_CAP_INTERNAL | MALLOC_CAP_8BIT);
    const unsigned psram_free = (unsigned)heap_caps_get_free_size(MALLOC_CAP_SPIRAM);

    // fw/ip/camera are ASCII and contain no control characters (camera is escaped).
    char body[512];
    int n = snprintf(body, sizeof(body),
                     "{\"fw\":\"%s\",\"proto\":%d,\"ip\":\"%s\",\"rssi\":%d,"
                     "\"uptime_ms\":%" PRIu64 ",\"sensor_hz\":%.1f,\"camera\":\"%s\","
                     "\"chewing\":%s,\"chews\":%" PRIu32 ",\"rate_cpm\":%.1f,"
                     "\"frames\":%" PRIu64 ",\"heap\":%u,\"psram_free\":%u}",
                     NG_FW_VERSION, NG_PROTO_VERSION, ip, ng_wifi_get_rssi(), ng_now_ms(),
                     (float)NG_SENSOR_HZ, camera_json, st.chewing ? "true" : "false", st.chews,
                     st.rate_cpm, st.frames, heap_free, psram_free);
    if (n < 0 || (size_t)n >= sizeof(body)) {
        return send_error(req, "500 Internal Server Error", "{\"error\":\"status overflow\"}");
    }
    httpd_resp_set_type(req, "application/json");
    httpd_resp_set_hdr(req, "Connection", "close");
    return httpd_resp_send(req, body, (ssize_t)n);
}

// ----------------------------------------------------------------- /capture

static esp_err_t h_capture(httpd_req_t *req)
{
    camera_fb_t *fb = ng_camera_acquire();
    if (fb == NULL) {
        return send_error(req, "503 Service Unavailable", "{\"error\":\"camera unavailable\"}");
    }

    uint64_t seq = 0;
    ng_state_inc_frames(&seq);
    const uint64_t ms = ng_now_ms();

    char ms_hdr[24];
    char seq_hdr[24];
    snprintf(ms_hdr, sizeof(ms_hdr), "%" PRIu64, ms);
    snprintf(seq_hdr, sizeof(seq_hdr), "%" PRIu64, seq);

    httpd_resp_set_type(req, "image/jpeg");
    httpd_resp_set_hdr(req, "X-Esp-Ms", ms_hdr);
    httpd_resp_set_hdr(req, "X-Seq", seq_hdr);
    httpd_resp_set_hdr(req, "Connection", "close");

    esp_err_t err = httpd_resp_send(req, (const char *)fb->buf, (ssize_t)fb->len);
    ng_camera_release(fb);
    return err;
}

// ----------------------------------------------------------------- /sensor

static esp_err_t h_sensor(httpd_req_t *req)
{
    const uint64_t since = parse_since(req);

    ng_sample_t *samples = ng_malloc_prefer_psram(NG_RING_SAMPLES * sizeof(ng_sample_t));
    if (samples == NULL) {
        return send_error(req, "500 Internal Server Error", "{\"error\":\"out of memory\"}");
    }
    const size_t count = ng_state_read_samples(since, samples, NG_RING_SAMPLES);

    const size_t capacity = count * NG_SENSOR_LINE_MAX + 64;
    char *body = ng_malloc_prefer_psram(capacity);
    if (body == NULL) {
        free(samples);
        return send_error(req, "500 Internal Server Error", "{\"error\":\"out of memory\"}");
    }

    size_t off = 0;
    for (size_t i = 0; i < count; i++) {
        const ng_sample_t *s = &samples[i];
        const int w = snprintf(body + off, capacity - off,
                               "S,%" PRIu64 ",%" PRIu64 ",%.1f,%.1f,%.1f,%d,%" PRIu32
                               ",%.1f,%.1f\n",
                               s->seq, s->device_ms, s->envelope, s->threshold, s->noise,
                               s->chewing ? 1 : 0, s->chews, s->rate_cpm, s->bias);
        if (w < 0 || (size_t)w >= capacity - off) {
            break;
        }
        off += (size_t)w;
    }
    free(samples);

    httpd_resp_set_type(req, "text/plain");
    httpd_resp_set_hdr(req, "Connection", "close");
    esp_err_t err = httpd_resp_send(req, body, (ssize_t)off);
    free(body);
    return err;
}

// ----------------------------------------------------------------- /events

static esp_err_t h_events(httpd_req_t *req)
{
    const uint64_t since = parse_since(req);

    ng_event_t *events = ng_malloc_prefer_psram(NG_RING_EVENTS * sizeof(ng_event_t));
    if (events == NULL) {
        return send_error(req, "500 Internal Server Error", "{\"error\":\"out of memory\"}");
    }
    const size_t count = ng_state_read_events(since, events, NG_RING_EVENTS);

    const size_t capacity = count * NG_EVENT_LINE_MAX + 64;
    char *body = ng_malloc_prefer_psram(capacity);
    if (body == NULL) {
        free(events);
        return send_error(req, "500 Internal Server Error", "{\"error\":\"out of memory\"}");
    }

    size_t off = 0;
    for (size_t i = 0; i < count; i++) {
        const ng_event_t *e = &events[i];
        int w;
        if (strcmp(e->event, "chew") == 0) {
            w = snprintf(body + off, capacity - off, "E,%" PRIu64 ",%" PRIu64 ",%s,%.1f\n",
                         e->seq, e->device_ms, e->event, e->value);
        } else {
            w = snprintf(body + off, capacity - off, "E,%" PRIu64 ",%" PRIu64 ",%s,%.0f\n",
                         e->seq, e->device_ms, e->event, e->value);
        }
        if (w < 0 || (size_t)w >= capacity - off) {
            break;
        }
        off += (size_t)w;
    }
    free(events);

    httpd_resp_set_type(req, "text/plain");
    httpd_resp_set_hdr(req, "Connection", "close");
    esp_err_t err = httpd_resp_send(req, body, (ssize_t)off);
    free(body);
    return err;
}

esp_err_t ng_http_start(void)
{
    httpd_config_t config = HTTPD_DEFAULT_CONFIG();
    config.server_port = 80;
    config.max_uri_handlers = 8;
    config.max_open_sockets = NG_HTTP_MAX_SOCKETS;
    config.lru_purge_enable = true;
    config.stack_size = NG_HTTP_STACK_SIZE;
    config.keep_alive_enable = false;
    config.core_id = 0;

    httpd_handle_t server = NULL;
    esp_err_t err = httpd_start(&server, &config);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "httpd_start: %s", esp_err_to_name(err));
        return err;
    }

    const httpd_uri_t uris[] = {
        {.uri = "/", .method = HTTP_GET, .handler = h_index, .user_ctx = NULL},
        {.uri = "/status", .method = HTTP_GET, .handler = h_status, .user_ctx = NULL},
        {.uri = "/capture", .method = HTTP_GET, .handler = h_capture, .user_ctx = NULL},
        {.uri = "/sensor", .method = HTTP_GET, .handler = h_sensor, .user_ctx = NULL},
        {.uri = "/events", .method = HTTP_GET, .handler = h_events, .user_ctx = NULL},
    };
    for (size_t i = 0; i < sizeof(uris) / sizeof(uris[0]); i++) {
        err = httpd_register_uri_handler(server, &uris[i]);
        if (err != ESP_OK) {
            ESP_LOGE(TAG, "register %s: %s", uris[i].uri, esp_err_to_name(err));
            httpd_stop(server);
            return err;
        }
    }
    ESP_LOGI(TAG, "HTTP server listening on port 80");
    return ESP_OK;
}
