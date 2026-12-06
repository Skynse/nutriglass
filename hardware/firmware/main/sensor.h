// 50 Hz piezo jaw-sensor task (core 1) and the ported Arduino chewing detector.
#pragma once

#include "esp_err.h"

// Creates the sensor task. Returns once the task exists; the ADC is opened
// inside the task so a missing piezo never blocks boot.
esp_err_t ng_sensor_start(void);
