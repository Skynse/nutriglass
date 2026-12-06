// HTTP API (docs/contracts.md §1) served with esp_http_server on port 80.
#pragma once

#include "esp_err.h"

// Starts the HTTP server task on core 0. Every response sets Content-Length
// (never chunked) and Connection: close.
esp_err_t ng_http_start(void);
