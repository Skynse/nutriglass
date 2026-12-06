// USB Serial/JTAG line provisioning (`NG ...` commands, docs/contracts.md §2).
#pragma once

#include "esp_err.h"

// Installs the USB Serial/JTAG driver (if the console has not already done so)
// and starts the provisioning task on core 0. Safe to call once.
esp_err_t ng_provision_start(void);

// Builds one response line and writes it in a single USB write. Exposed for
// modules that want to report asynchronously (currently unused).
void ng_provision_emit(const char *line);
